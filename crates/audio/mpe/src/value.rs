// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MpeValue`]: one 14-bit controller value.

use crate::MpeError;

const MAX: u16 = 0x3FFF;
const CENTRE: u16 = 0x2000;

/// A controller value held with 14-bit resolution, in the role of JUCE's `MPEValue`: a
/// velocity, pitch bend, pressure or timbre. The default is the centre.
///
/// The centre is 8192, so there is one more step below it than above it. Conversions keep
/// the minimum, centre and maximum exact at every resolution: 7-bit 0, 64 and 127, and signed
/// -1, 0 and 1, are the 14-bit values 0, 8192 and 16383.
/// ```
/// use syrp_mpe::MpeValue;
/// assert_eq!(MpeValue::from_7bit(127)?, MpeValue::max_value());
/// assert_eq!(MpeValue::from_14bit(8192)?.as_signed_float(), 0.0);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEValue")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MpeValue(u16);

impl Default for MpeValue {
    fn default() -> Self {
        Self::centre_value()
    }
}

impl MpeValue {
    /// A value from 7 bits (0 to 127); more is [`MpeError::ValueOutOfRange`].
    ///
    /// Up to 64 the value is shifted up. Above 64 the low bits are filled by repeating the
    /// value's own low bits, so that 127 reaches the maximum (Syrp's choice, the scaling MIDI
    /// 2.0 uses to widen values with a centre). [`as_7bit`](Self::as_7bit) undoes it exactly.
    /// ```
    /// use syrp_mpe::MpeValue;
    /// assert_eq!(MpeValue::from_7bit(64)?, MpeValue::centre_value());
    /// assert!(MpeValue::from_7bit(128).is_err());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "from7BitInt")]
    pub fn from_7bit(value: u8) -> Result<Self, MpeError> {
        let wide = u16::from(value) << 7;
        match value {
            0..=64 => Ok(MpeValue(wide)),
            65..=127 => {
                let low = u16::from(value & 0x3F);
                Ok(MpeValue(wide | low << 1 | low >> 5))
            }
            _ => Err(MpeError::ValueOutOfRange),
        }
    }

    /// A value from 14 bits (0 to 16383); more is [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::MpeValue;
    /// assert_eq!(MpeValue::from_14bit(300)?.as_14bit(), 300);
    /// assert!(MpeValue::from_14bit(16384).is_err());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "from14BitInt")]
    pub fn from_14bit(value: u16) -> Result<Self, MpeError> {
        if value > MAX {
            return Err(MpeError::ValueOutOfRange);
        }
        Ok(MpeValue(value))
    }

    /// The nearest value to a float from 0.0 to 1.0. Values outside are clamped; NaN is
    /// [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::MpeValue;
    /// assert_eq!(MpeValue::from_unsigned_float(1.0)?, MpeValue::max_value());
    /// assert_eq!(MpeValue::from_unsigned_float(-3.0)?, MpeValue::min_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "fromUnsignedFloat")]
    pub fn from_unsigned_float(value: f32) -> Result<Self, MpeError> {
        if value.is_nan() {
            return Err(MpeError::ValueOutOfRange);
        }
        Ok(MpeValue(
            (value.clamp(0.0, 1.0) * f32::from(MAX)).round() as u16
        ))
    }

    /// The nearest value to a float from -1.0 to 1.0, with 0.0 at the centre. Values outside
    /// are clamped; NaN is [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::MpeValue;
    /// assert_eq!(MpeValue::from_signed_float(0.0)?, MpeValue::centre_value());
    /// assert_eq!(MpeValue::from_signed_float(-1.0)?, MpeValue::min_value());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "fromSignedFloat")]
    pub fn from_signed_float(value: f32) -> Result<Self, MpeError> {
        if value.is_nan() {
            return Err(MpeError::ValueOutOfRange);
        }
        let value = value.clamp(-1.0, 1.0);
        let centre = f32::from(CENTRE);
        let span = if value < 0.0 { centre } else { centre - 1.0 };
        Ok(MpeValue((centre + value * span).round() as u16))
    }

    /// The smallest value, 0.
    /// ```
    /// assert_eq!(syrp_mpe::MpeValue::min_value().as_14bit(), 0);
    /// ```
    #[doc(alias = "minValue")]
    #[must_use]
    pub const fn min_value() -> Self {
        MpeValue(0)
    }

    /// The centre, 8192.
    /// ```
    /// assert_eq!(syrp_mpe::MpeValue::centre_value().as_7bit(), 64);
    /// ```
    #[doc(alias = "centreValue")]
    #[must_use]
    pub const fn centre_value() -> Self {
        MpeValue(CENTRE)
    }

    /// The largest value, 16383.
    /// ```
    /// assert_eq!(syrp_mpe::MpeValue::max_value().as_unsigned_float(), 1.0);
    /// ```
    #[doc(alias = "maxValue")]
    #[must_use]
    pub const fn max_value() -> Self {
        MpeValue(MAX)
    }

    /// The top 7 bits, 0 to 127. Finer resolution is lost.
    /// ```
    /// assert_eq!(syrp_mpe::MpeValue::from_14bit(8191).unwrap().as_7bit(), 63);
    /// ```
    #[doc(alias = "as7BitInt")]
    #[must_use]
    pub const fn as_7bit(self) -> u8 {
        (self.0 >> 7) as u8
    }

    /// The 14-bit value, 0 to 16383.
    /// ```
    /// assert_eq!(syrp_mpe::MpeValue::default().as_14bit(), 8192);
    /// ```
    #[doc(alias = "as14BitInt")]
    #[must_use]
    pub const fn as_14bit(self) -> u16 {
        self.0
    }

    /// The value as 0.0 to 1.0.
    /// ```
    /// assert_eq!(syrp_mpe::MpeValue::min_value().as_unsigned_float(), 0.0);
    /// ```
    #[doc(alias = "asUnsignedFloat")]
    #[must_use]
    pub fn as_unsigned_float(self) -> f32 {
        f32::from(self.0) / f32::from(MAX)
    }

    /// The value as -1.0 to 1.0, with the centre at 0.0.
    /// ```
    /// assert_eq!(syrp_mpe::MpeValue::max_value().as_signed_float(), 1.0);
    /// ```
    #[doc(alias = "asSignedFloat")]
    #[must_use]
    pub fn as_signed_float(self) -> f32 {
        let centre = f32::from(CENTRE);
        let span = if self.0 < CENTRE {
            centre
        } else {
            centre - 1.0
        };
        (f32::from(self.0) - centre) / span
    }
}
