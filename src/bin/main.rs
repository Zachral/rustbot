#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer};
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;

use esp_hal::mcpwm::timer::PwmWorkingMode;
use esp_hal::mcpwm::{McPwm, PeripheralClockConfig};
use esp_hal::time::Rate;
use joystick::{Axis, joystick_controller_init, map_joystick_raw_to_degree};
use rustbot_common::{MAX_ANGLE_DEGREE, MIN_ANGLE_DEGREE};
use servos::{ServoType, servo_init};

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

const DEADZONE: f32 = 0.12;
const JOINT_SPEED: f32 = 20.0; // degrees per second at full deflection

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    // generator version: 1.4.0
    // generator parameters: -o esp32 -o esp32-wroom-32 -o embassy -o unstable-hal -o log -o esp-backtrace -o vscode

    esp_println::logger::init_logger_from_env();
    println!("main started");
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);
    let clock_cfg = PeripheralClockConfig::with_frequency(Rate::from_mhz(32)).unwrap();
    let mut pwm0 = McPwm::new(peripherals.MCPWM0, clock_cfg);
    let mut pwm1 = McPwm::new(peripherals.MCPWM1, clock_cfg);
    let mut gripping = false;

    //Servo setup
    let mut servo_waist = servo_init(
        pwm0.operator0,
        &pwm0.timer0,
        peripherals.GPIO26,
        ServoType::Mg996r,
    );

    let mut servo_shoulder = servo_init(
        pwm0.operator1,
        &pwm0.timer0,
        peripherals.GPIO27,
        ServoType::Mg996r,
    );

    let mut servo_elbow = servo_init(
        pwm0.operator2,
        &pwm0.timer0,
        peripherals.GPIO25,
        ServoType::Mg996r,
    );

    let mut servo_wrist_pitch = servo_init(
        pwm1.operator0,
        &pwm1.timer0,
        peripherals.GPIO22,
        ServoType::Ts90a,
    );

    let mut servo_wrist_roll = servo_init(
        pwm1.operator1,
        &pwm1.timer0,
        peripherals.GPIO16,
        ServoType::Ts90a,
    );

    let mut servo_grip = servo_init(
        pwm1.operator2,
        &pwm1.timer0,
        peripherals.GPIO17,
        ServoType::Ts90a,
    );
    let mut grip_angle: i32 = 90;
    servo_grip.set_angle(grip_angle);

    //joystick
    let mut joysticks = joystick_controller_init(
        peripherals.ADC1,
        peripherals.GPIO34,
        peripherals.GPIO35,
        peripherals.GPIO32,
        peripherals.GPIO33,
        peripherals.GPIO18,
        peripherals.GPIO19,
    );

    let mut print_vals = true;

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    let _spawner = spawner;
    let timer_clock_cfg = clock_cfg
        .timer_clock_with_frequency(19_999, PwmWorkingMode::Increase, Rate::from_hz(50))
        .unwrap();

    pwm0.timer0.start(timer_clock_cfg);
    pwm1.timer0.start(timer_clock_cfg);

    let first_read = loop {
        match joysticks.read() {
            Ok(readings) => {
                servo_shoulder.set_angle(map_joystick_raw_to_degree(readings.right_x));
                servo_waist.set_angle(map_joystick_raw_to_degree(readings.right_y));
                servo_elbow.set_angle(map_joystick_raw_to_degree(readings.left_y));
                servo_wrist_pitch.set_angle(map_joystick_raw_to_degree(readings.left_x));

                break readings;
            }
            Err(_) => {
                println!("Initial joystick ADC read failed; retrying");
                Timer::after(Duration::from_millis(100)).await;
            }
        };
    };

    println!(
        "First reading:\nRX: {:?}\nRY: {:?}\nLX: {:?}\nLY: {:?}",
        first_read.right_x, first_read.right_y, first_read.left_x, first_read.left_y
    );

    let right_x = Axis::new(first_read.right_x, 4095, DEADZONE, false);
    let right_y = Axis::new(first_read.right_y, 4095, DEADZONE, false);
    let left_x = Axis::new(first_read.left_x, 4095, DEADZONE, false);
    let left_y = Axis::new(first_read.left_y, 4095, DEADZONE, false);

    let mut shoulder = map_joystick_raw_to_degree(first_read.right_x) as f32;
    let mut waist = map_joystick_raw_to_degree(first_read.right_y) as f32;
    let mut elbow = map_joystick_raw_to_degree(first_read.left_y) as f32;
    let mut wrist_pitch = map_joystick_raw_to_degree(first_read.left_x) as f32;

    let mut last_sample: Option<Instant> = None;

    fn move_joint(angle: &mut f32, deflection: f32, dt_seconds: f32) {
        *angle = (*angle + deflection * JOINT_SPEED * dt_seconds)
            .clamp(MIN_ANGLE_DEGREE as f32, MAX_ANGLE_DEGREE as f32);
    }

    loop {
        let mut paused_for_grip = false;
        let left_btn = joysticks.left_btn_pressed();
        let right_btn = joysticks.right_btn_pressed();

        while joysticks.left_btn_pressed() && joysticks.right_btn_pressed() && !gripping {
            paused_for_grip = true;
            println!("GRIPPING");
            grip_angle = (grip_angle + 1).min(MAX_ANGLE_DEGREE);
            println!("Grip angle is: {:?}", grip_angle);
            servo_grip.set_angle(grip_angle);
            Timer::after(Duration::from_millis(20)).await;

            if !joysticks.left_btn_pressed() || !joysticks.right_btn_pressed() {
                gripping = true;
                println!("GRIPPING IS TRUE");
            }
        }

        while joysticks.left_btn_pressed() && joysticks.right_btn_pressed() && gripping {
            paused_for_grip = true;
            println!("RELEASING");
            grip_angle = (grip_angle - 1).max(MIN_ANGLE_DEGREE);
            println!("Release angle is: {:?}", grip_angle);
            servo_grip.set_angle(grip_angle);
            Timer::after(Duration::from_millis(20)).await;

            if !joysticks.left_btn_pressed() || !joysticks.right_btn_pressed() {
                gripping = false;
                println!("GRIPPING IS FALSE");
            }
        }
        if paused_for_grip {
            last_sample = None;
        }

        if left_btn {
            println!("LEFT BUTTON PRESSED");
            servo_wrist_roll.set_pulse_width(1400);
        } else if right_btn {
            println!("RIGHT BUTTON PRESSED");
            servo_wrist_roll.set_pulse_width(1600);
        } else {
            servo_wrist_roll.set_pulse_width(1500);
        }
        
        match joysticks.read() {
            Ok(readings) => {
                let now = Instant::now();
                let dt_seconds = match last_sample {
                    Some(last) => (now - last).as_millis() as f32 / 1000.0,
                    None => 0.0,
                };
                last_sample = Some(now);

                // Limit movement after an unexpectedly long delay.
                let dt_seconds = dt_seconds.min(0.1);

                move_joint(
                    &mut shoulder,
                    right_x.normalize(readings.right_x),
                    dt_seconds,
                );
                move_joint(&mut waist, right_y.normalize(readings.right_y), dt_seconds);
                move_joint(&mut elbow, left_y.normalize(readings.left_y), dt_seconds);
                move_joint(
                    &mut wrist_pitch,
                    left_x.normalize(readings.left_x),
                    dt_seconds,
                );

                servo_shoulder.set_angle(shoulder as i32);
                servo_waist.set_angle(waist as i32);
                servo_elbow.set_angle(elbow as i32);
                servo_wrist_pitch.set_angle(wrist_pitch as i32);
            }
            Err(_) => {
                last_sample = None;
                println!("Joystick ADC read failed");
            }
        }

        Timer::after(Duration::from_millis(50)).await;
    }
}
