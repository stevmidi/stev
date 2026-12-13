//! A plugin parameter's plain range and the normalized `0.0..=1.0` the knobs
//! work in, shared by the formats whose parameters have plain values: CLAP
//! and AU. VST3's are normalized already.

/// A parameter's plain range, fixed for as long as the plugin stays active:
/// CLAP only lets it change while deactivated, and Stev never deactivates a
/// loaded plugin (`request_restart` is ignored); an AU's parameter list is
/// read once at load.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ParamRange {
    /// Its lowest plain value.
    pub(super) min: f64,
    /// Its highest plain value.
    pub(super) max: f64,
    /// Whether it takes whole numbers only (`CLAP_PARAM_IS_STEPPED`, an AU's indexed or boolean unit).
    pub(super) stepped: bool,
}

impl ParamRange {
    /// `plain` as a share of the range, `0.0..=1.0`. A range with nothing in
    /// it reads as 0.
    pub(super) fn normalized(self, plain: f64) -> f64 {
        let span = self.max - self.min;
        if span > 0.0 {
            ((plain - self.min) / span).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// The plain value `normalized` of the way up the range. A stepped value
    /// is rounded, since the plugin truncates: a position a rounding error
    /// under its whole number would otherwise land a step low.
    pub(super) fn plain(self, normalized: f64) -> f64 {
        let plain = self.min + normalized.clamp(0.0, 1.0) * (self.max - self.min);
        if self.stepped { plain.round() } else { plain }
    }

    /// How many steps it moves in, 0 for a parameter that moves smoothly.
    pub(super) fn steps(self) -> u32 {
        if self.stepped {
            (self.max - self.min).round() as u32
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_value_maps_to_its_share_of_the_range_and_back() {
        let range = ParamRange {
            min: -12.0,
            max: 12.0,
            stepped: false,
        };
        assert_eq!(range.normalized(-12.0), 0.0);
        assert_eq!(range.normalized(0.0), 0.5);
        assert_eq!(range.normalized(12.0), 1.0);
        assert_eq!(range.plain(0.0), -12.0);
        assert_eq!(range.plain(0.25), -6.0);
        assert_eq!(range.plain(1.0), 12.0);
    }

    #[test]
    fn a_value_outside_the_range_is_held_to_it() {
        let range = ParamRange {
            min: 0.0,
            max: 10.0,
            stepped: false,
        };
        assert_eq!(range.normalized(-1.0), 0.0);
        assert_eq!(range.normalized(11.0), 1.0);
        assert_eq!(range.plain(1.5), 10.0);
    }

    #[test]
    fn a_range_with_nothing_in_it_reads_as_its_only_value() {
        let range = ParamRange {
            min: 3.0,
            max: 3.0,
            stepped: false,
        };
        assert_eq!(range.normalized(3.0), 0.0);
        assert_eq!(range.plain(0.7), 3.0);
    }

    /// A knob's positions (`snap_to_steps`) are `k / steps`, and each has to
    /// reach the plugin as its own whole number.
    #[test]
    fn every_position_of_a_stepped_parameter_lands_on_its_whole_number() {
        for steps in 1..=128u32 {
            let range = ParamRange {
                min: -3.0,
                max: f64::from(steps) - 3.0,
                stepped: true,
            };
            assert_eq!(range.steps(), steps);
            for position in 0..=steps {
                let value = f64::from(position) / f64::from(steps);
                assert_eq!(range.plain(value), f64::from(position) - 3.0);
                assert_eq!(range.normalized(range.plain(value)), value);
            }
        }
    }

    #[test]
    fn a_smooth_parameter_has_no_steps() {
        let range = ParamRange {
            min: 0.0,
            max: 5.0,
            stepped: false,
        };
        assert_eq!(range.steps(), 0);
        assert_eq!(range.plain(0.31), 0.31 * 5.0);
    }
}
