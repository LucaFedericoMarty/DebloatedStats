//! Statistics over recorded samples.

use crate::reading::{Sample, SensorId};
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub min: f64,
    pub avg: f64,
    pub max: f64,
    /// Average over the second half of the run, once temperatures settle.
    pub settled_avg: f64,
}

/// Summarizes one sensor. Returns `None` if it never gave a usable value.
///
/// If no value falls in the second half of the run, the settled average is the
/// overall average.
pub fn summarize<S: Borrow<Sample>>(samples: &[S], id: &SensorId) -> Option<Summary> {
    let start = samples.first()?.borrow().at;
    let end = samples.last()?.borrow().at;
    let halfway = start + end.saturating_sub(start) / 2;

    let values: Vec<_> = samples
        .iter()
        .map(Borrow::borrow)
        .filter_map(|s: &Sample| Some((s.at, s.get(id)?.value()?)))
        .collect();

    let avg = mean(values.iter().map(|(_, v)| *v))?;
    let settled = values.iter().filter(|(at, _)| *at >= halfway);
    Some(Summary {
        min: values.iter().map(|(_, v)| *v).fold(f64::INFINITY, f64::min),
        avg,
        max: values
            .iter()
            .map(|(_, v)| *v)
            .fold(f64::NEG_INFINITY, f64::max),
        settled_avg: mean(settled.map(|(_, v)| *v)).unwrap_or(avg),
    })
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, count) = values.fold((0.0, 0u32), |(s, n), v| (s + v, n + 1));
    (count > 0).then(|| sum / f64::from(count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::Reading;
    use std::time::Duration;

    fn id() -> SensorId {
        SensorId("cpu/package".into())
    }

    fn samples(readings: &[Reading]) -> Vec<Sample> {
        readings
            .iter()
            .enumerate()
            .map(|(i, r)| Sample {
                at: Duration::from_secs(i as u64),
                readings: vec![(id(), r.clone())],
            })
            .collect()
    }

    #[test]
    fn summarizes_min_average_max_and_settled_average() {
        let s = samples(&[10.0, 20.0, 30.0, 40.0].map(Reading::Value));
        let expected = Summary {
            min: 10.0,
            avg: 25.0,
            max: 40.0,
            settled_avg: 35.0,
        };
        assert_eq!(summarize(&s, &id()), Some(expected));
    }

    #[test]
    fn skips_readings_that_are_not_usable_values() {
        let s = samples(&[
            Reading::Value(10.0),
            Reading::Error("gone".into()),
            Reading::Value(f64::NAN),
            Reading::NeedsPermission,
            Reading::Value(30.0),
        ]);
        let expected = Summary {
            min: 10.0,
            avg: 20.0,
            max: 30.0,
            settled_avg: 30.0,
        };
        assert_eq!(summarize(&s, &id()), Some(expected));
    }

    #[test]
    fn settled_average_uses_elapsed_time_not_sample_count() {
        let mut s = samples(&[10.0, 20.0, 30.0, 40.0].map(Reading::Value));
        s[3].at = Duration::from_secs(10);
        assert_eq!(summarize(&s, &id()).unwrap().settled_avg, 40.0);
    }

    #[test]
    fn a_single_value_is_its_own_summary() {
        let s = samples(&[Reading::Value(42.0)]);
        let expected = Summary {
            min: 42.0,
            avg: 42.0,
            max: 42.0,
            settled_avg: 42.0,
        };
        assert_eq!(summarize(&s, &id()), Some(expected));
    }

    #[test]
    fn no_values_gives_no_summary() {
        assert_eq!(summarize::<Sample>(&[], &id()), None);
        assert_eq!(summarize(&samples(&[Reading::NotSupported]), &id()), None);
        let other = SensorId("gpu/edge".into());
        assert_eq!(summarize(&samples(&[Reading::Value(1.0)]), &other), None);
    }
}
