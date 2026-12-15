//! Joystick axis calibration and normalisation.

/// A single analog axis, calibrated at its rest position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    center: u16,
    full_scale: u16,
    deadzone: f32,
    inverted: bool,
}

impl Axis {
    /// `center`: raw reading at rest, `full_scale`: maximum raw reading
    /// (4095 for a 12-bit ADC), `deadzone`: fraction of travel (0..1) ignored.
    pub const fn new(center: u16, full_scale: u16, deadzone: f32, inverted: bool) -> Self {
        Self {
            center,
            full_scale,
            deadzone,
            inverted,
        }
    }

    /// Normalised deflection in `-1.0..=1.0` with the deadzone removed.
    pub fn normalize(&self, raw: u16) -> f32 {
        let raw = raw.min(self.full_scale);
        let v = if raw >= self.center {
            let span = self.full_scale.saturating_sub(self.center).max(1);
            f32::from(raw - self.center) / f32::from(span)
        } else {
            -f32::from(self.center - raw) / f32::from(self.center.max(1))
        };
        let mag = v.abs();
        let out = if mag <= self.deadzone {
            0.0
        } else {
            (mag - self.deadzone) / (1.0 - self.deadzone)
        };
        let out = out.min(1.0).copysign(v);
        if self.inverted { -out } else { out }
    }
}
