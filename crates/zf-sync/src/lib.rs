// SPDX-License-Identifier: AGPL-3.0-or-later
//! Video-to-log alignment. See docs/LLD.md section 6.
//!
//! This crate is the arithmetic only: given two signals that should rise and fall together
//! (how loud the motors are in a video's sound against the motor outputs in the log; how much
//! the picture changes against how fast the craft turns), it finds how far one has to be
//! shifted to lie on the other, and says how sure it is. Getting the signals out of a video
//! or a log is the business of `zf-media` and `zf-store`.

pub use zf_model as model;

mod fft;

pub use fft::amplitude_spectrum;

/// Where a probe signal fits on a reference signal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    /// Time on the reference at which the probe starts, in seconds from the reference's first
    /// sample. Negative when the probe starts before the reference does.
    pub start_s: f64,
    /// Correlation at that place, -1 to 1 (scaled down where the two only partly overlap).
    pub score: f64,
    /// 0 to 1: high when the best place stands clear of every other and the two signals
    /// really do move together there.
    pub confidence: f64,
}

/// Where `align` may look.
#[derive(Debug, Clone, Copy, Default)]
pub struct Limits {
    /// Only starts within this range of reference time, in seconds, are considered.
    pub window_s: Option<(f64, f64)>,
}

/// The least the two signals must overlap for a place to count, in seconds.
const MIN_OVERLAP_S: f64 = 5.0;
/// Another place this far from the best one counts as a rival, not as its shoulder.
const RIVAL_DISTANCE_S: f64 = 2.0;
/// A best correlation below this is weak evidence whatever its rivals look like.
const SOLID_SCORE: f64 = 0.5;

/// Finds where `probe` fits best on `reference`. Both are sampled at `rate_hz`; values that
/// are not finite count as missing. `None` when either is too short or flat to say anything.
///
/// Every shift is scored by the correlation of the parts that overlap, so a probe may hang
/// over either end of the reference (a camera started before the log, or stopped after it),
/// as long as at least five seconds or half of the shorter signal overlap. A partial overlap
/// counts for less, in proportion to the square root of its share.
pub fn align(reference: &[f64], probe: &[f64], rate_hz: f64, limits: Limits) -> Option<Match> {
    let (m, n) = (reference.len(), probe.len());
    let min_overlap = ((MIN_OVERLAP_S * rate_hz) as usize)
        .max(m.min(n) / 2)
        .max(8);
    if m < min_overlap || n < min_overlap || rate_hz.is_nan() || rate_hz <= 0.0 {
        return None;
    }
    let reference = centred(reference)?;
    let probe = centred(probe)?;

    // Sum over the overlap of reference[i] * probe[i - shift], for every shift at once.
    let size = (m + n).next_power_of_two();
    let products = fft::cross_products(&reference, &probe, size);
    let product_at = |shift: i64| -> f64 {
        if shift >= 0 {
            products[shift as usize]
        } else {
            products[(size as i64 + shift) as usize]
        }
    };
    let sums = |x: &[f64]| -> (Vec<f64>, Vec<f64>) {
        let mut plain = vec![0.0; x.len() + 1];
        let mut squares = vec![0.0; x.len() + 1];
        for (i, v) in x.iter().enumerate() {
            plain[i + 1] = plain[i] + v;
            squares[i + 1] = squares[i] + v * v;
        }
        (plain, squares)
    };
    let (ref_sum, ref_squares) = sums(&reference);
    let (probe_sum, probe_squares) = sums(&probe);

    let lowest = min_overlap as i64 - n as i64;
    let highest = m as i64 - min_overlap as i64;
    let (from, to) = match limits.window_s {
        Some((a, b)) => (
            ((a * rate_hz).floor() as i64).max(lowest),
            ((b * rate_hz).ceil() as i64).min(highest),
        ),
        None => (lowest, highest),
    };
    if to < from {
        return None;
    }
    let full = m.min(n) as f64;
    let score_at = |shift: i64| -> f64 {
        let a = shift.max(0) as usize;
        let b = ((shift + n as i64).min(m as i64)) as usize;
        let (pa, pb) = ((a as i64 - shift) as usize, (b as i64 - shift) as usize);
        let count = (b - a) as f64;
        let sx = ref_sum[b] - ref_sum[a];
        let sy = probe_sum[pb] - probe_sum[pa];
        let vx = ref_squares[b] - ref_squares[a] - sx * sx / count;
        let vy = probe_squares[pb] - probe_squares[pa] - sy * sy / count;
        if vx <= 1e-12 * count || vy <= 1e-12 * count {
            return 0.0;
        }
        let r = ((product_at(shift) - sx * sy / count) / (vx * vy).sqrt()).clamp(-1.0, 1.0);
        // A short overlap correlates well by chance more easily than a long one.
        r * (count / full).sqrt()
    };
    let scores: Vec<f64> = (from..=to).map(score_at).collect();
    let (best, &score) = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    if score <= 0.0 {
        return None;
    }
    // Between samples: the top of the parabola through the best score and its neighbours.
    let fraction = if best > 0 && best + 1 < scores.len() {
        let (left, right) = (scores[best - 1], scores[best + 1]);
        let bend = left - 2.0 * score + right;
        if bend < 0.0 {
            (0.5 * (left - right) / bend).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let apart = (RIVAL_DISTANCE_S * rate_hz).ceil() as usize;
    let rival = scores
        .iter()
        .enumerate()
        .filter(|(i, _)| i.abs_diff(best) >= apart)
        .map(|(_, s)| *s)
        .fold(0.0, f64::max);
    let confidence = ((1.0 - rival / score) * (score / SOLID_SCORE).min(1.0)).clamp(0.0, 1.0);
    Some(Match {
        start_s: (from as f64 + best as f64 + fraction) / rate_hz,
        score,
        confidence,
    })
}

/// The signal with its mean taken off and missing values put at the mean. `None` when it has
/// no values or does not vary.
fn centred(signal: &[f64]) -> Option<Vec<f64>> {
    let known: Vec<f64> = signal.iter().copied().filter(|v| v.is_finite()).collect();
    if known.len() < 2 {
        return None;
    }
    let mean = known.iter().sum::<f64>() / known.len() as f64;
    if known.iter().all(|v| (v - mean).abs() < 1e-12) {
        return None;
    }
    Some(
        signal
            .iter()
            .map(|v| if v.is_finite() { v - mean } else { 0.0 })
            .collect(),
    )
}

/// Makes a raw signal fit for comparing: slow change over `detrend_s` seconds is taken out (a
/// battery running down, the light changing), then it is averaged over `smooth_s` seconds so
/// that small errors in timing do not count. Missing values stay missing.
pub fn prepare(signal: &[f64], rate_hz: f64, smooth_s: f64, detrend_s: f64) -> Vec<f64> {
    let width = |seconds: f64| ((seconds * rate_hz).round() as usize).max(1);
    let trend = moving_average(signal, width(detrend_s));
    let flat: Vec<f64> = signal.iter().zip(&trend).map(|(v, t)| v - t).collect();
    moving_average(&flat, width(smooth_s))
}

/// The mean of the values within `width` samples around each sample, missing ones left out.
fn moving_average(signal: &[f64], width: usize) -> Vec<f64> {
    if width <= 1 {
        return signal.to_vec();
    }
    let mut sum = vec![0.0; signal.len() + 1];
    let mut count = vec![0usize; signal.len() + 1];
    for (i, v) in signal.iter().enumerate() {
        sum[i + 1] = sum[i] + if v.is_finite() { *v } else { 0.0 };
        count[i + 1] = count[i] + usize::from(v.is_finite());
    }
    let half = width / 2;
    (0..signal.len())
        .map(|i| {
            if !signal[i].is_finite() {
                return f64::NAN;
            }
            let a = i.saturating_sub(half);
            let b = (i + width - half).min(signal.len());
            (sum[b] - sum[a]) / (count[b] - count[a]) as f64
        })
        .collect()
}

/// Brings a signal sampled at `from_hz` to `to_hz` by drawing straight lines between samples.
pub fn resample(signal: &[f64], from_hz: f64, to_hz: f64) -> Vec<f64> {
    if signal.is_empty() {
        return Vec::new();
    }
    let length = ((signal.len() - 1) as f64 * to_hz / from_hz).floor() as usize + 1;
    (0..length)
        .map(|i| {
            let at = i as f64 * from_hz / to_hz;
            let left = (at.floor() as usize).min(signal.len() - 1);
            let right = (left + 1).min(signal.len() - 1);
            let part = at - left as f64;
            signal[left] * (1.0 - part) + signal[right] * part
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repeatable signal with no rhythm to it: noise, smoothed a little.
    fn wander(length: usize, seed: u64) -> Vec<f64> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut noise = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        };
        let raw: Vec<f64> = (0..length).map(|_| noise()).collect();
        moving_average(&raw, 7)
    }

    #[test]
    fn finds_a_piece_inside_the_whole() {
        let reference = wander(6000, 1);
        // 40 seconds of it from 123.4 s on, at 10 Hz, louder and with a noise of its own.
        let extra = wander(400, 2);
        let probe: Vec<f64> = (0..400)
            .map(|i| 3.0 * reference[1234 + i] + 0.2 * extra[i] + 7.0)
            .collect();
        let found = align(&reference, &probe, 10.0, Limits::default()).unwrap();
        assert!((found.start_s - 123.4).abs() < 0.05, "{found:?}");
        assert!(found.score > 0.8 && found.confidence > 0.5, "{found:?}");
    }

    #[test]
    fn finds_a_place_between_samples() {
        // The probe is the reference read a third of a sample late.
        let fine = wander(60_000, 3);
        let smooth = moving_average(&fine, 200);
        let reference: Vec<f64> = (0..3000).map(|i| smooth[i * 20]).collect();
        let probe: Vec<f64> = (0..600).map(|i| smooth[(1000 + i) * 20 + 7]).collect();
        let found = align(&reference, &probe, 50.0, Limits::default()).unwrap();
        assert!(
            (found.start_s - (20.0 + 0.35 / 50.0)).abs() < 0.004,
            "{found:?}"
        );
    }

    #[test]
    fn a_probe_may_start_before_the_reference() {
        let whole = wander(3000, 4);
        let reference = &whole[500..];
        let probe = &whole[300..1200];
        let found = align(reference, probe, 10.0, Limits::default()).unwrap();
        assert!((found.start_s + 20.0).abs() < 0.05, "{found:?}");
    }

    #[test]
    fn unrelated_signals_get_no_confidence() {
        let found = align(&wander(6000, 5), &wander(400, 6), 10.0, Limits::default());
        assert!(found.is_none_or(|m| m.confidence < 0.3), "{found:?}");
    }

    #[test]
    fn a_repeating_signal_is_not_trusted() {
        // A steady rhythm fits equally well every period.
        let wave = |i: usize| (i as f64 * 0.2).sin();
        let reference: Vec<f64> = (0..3000).map(wave).collect();
        let probe: Vec<f64> = (700..1100).map(wave).collect();
        let found = align(&reference, &probe, 10.0, Limits::default()).unwrap();
        assert!(found.score > 0.99 && found.confidence < 0.1, "{found:?}");
    }

    #[test]
    fn the_window_decides_between_look_alikes() {
        let mut reference = wander(4000, 7);
        let piece: Vec<f64> = reference[500..900].to_vec();
        reference.splice(2500..2900, piece.iter().copied());
        let anywhere = align(&reference, &piece, 10.0, Limits::default()).unwrap();
        assert!(anywhere.confidence < 0.1, "{anywhere:?}");
        let limits = Limits {
            window_s: Some((230.0, 270.0)),
        };
        let found = align(&reference, &piece, 10.0, limits).unwrap();
        assert!(
            (found.start_s - 250.0).abs() < 0.05 && found.confidence > 0.5,
            "{found:?}"
        );
    }

    #[test]
    fn gaps_and_short_or_flat_signals() {
        let mut reference = wander(3000, 8);
        let probe: Vec<f64> = reference[1000..1500].to_vec();
        for v in &mut reference[1100..1130] {
            *v = f64::NAN;
        }
        let found = align(&reference, &probe, 10.0, Limits::default()).unwrap();
        assert!((found.start_s - 100.0).abs() < 0.05, "{found:?}");
        assert!(align(&reference, &probe[..20], 10.0, Limits::default()).is_none());
        assert!(align(&reference, &[1.0; 500], 10.0, Limits::default()).is_none());
    }

    #[test]
    fn prepare_takes_out_the_slow_part() {
        let ramp: Vec<f64> = (0..1000)
            .map(|i| i as f64 * 0.01 + (i as f64 * 0.5).sin())
            .collect();
        let ready = prepare(&ramp, 10.0, 0.1, 10.0);
        let middle = &ready[100..900];
        let mean = middle.iter().sum::<f64>() / middle.len() as f64;
        assert!(mean.abs() < 0.02, "{mean}");
        assert_eq!(resample(&[0.0, 10.0, 20.0], 10.0, 50.0).len(), 11);
        assert_eq!(resample(&[0.0, 10.0, 20.0], 10.0, 50.0)[7], 14.0);
    }
}
