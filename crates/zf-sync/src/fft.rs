// SPDX-License-Identifier: AGPL-3.0-or-later
//! A plain radix-2 Fourier transform, enough to correlate two signals at every shift at once.

use std::f64::consts::PI;

/// In place, on a length that is a power of two. `inverse` leaves out the division by the
/// length; the caller does it.
fn transform(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = 2.0 * PI / len as f64 * if inverse { 1.0 } else { -1.0 };
        let (step_re, step_im) = (angle.cos(), angle.sin());
        for start in (0..n).step_by(len) {
            let (mut w_re, mut w_im) = (1.0, 0.0);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let (t_re, t_im) = (re[b] * w_re - im[b] * w_im, re[b] * w_im + im[b] * w_re);
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                (w_re, w_im) = (
                    w_re * step_re - w_im * step_im,
                    w_re * step_im + w_im * step_re,
                );
            }
        }
        len <<= 1;
    }
}

/// For every shift `s`, the sum of `x[i] * y[i - s]` over the `i` where both exist. Shift `s`
/// is at index `s` when it is zero or more and at `size + s` when it is negative. `size` is a
/// power of two of at least `x.len() + y.len()`.
pub fn cross_products(x: &[f64], y: &[f64], size: usize) -> Vec<f64> {
    let padded = |v: &[f64]| {
        let mut re = v.to_vec();
        re.resize(size, 0.0);
        re
    };
    let (mut x_re, mut x_im) = (padded(x), vec![0.0; size]);
    let (mut y_re, mut y_im) = (padded(y), vec![0.0; size]);
    transform(&mut x_re, &mut x_im, false);
    transform(&mut y_re, &mut y_im, false);
    // X times the conjugate of Y.
    for i in 0..size {
        let (re, im) = (
            x_re[i] * y_re[i] + x_im[i] * y_im[i],
            x_im[i] * y_re[i] - x_re[i] * y_im[i],
        );
        x_re[i] = re;
        x_im[i] = im;
    }
    transform(&mut x_re, &mut x_im, true);
    x_re.iter().map(|v| v / size as f64).collect()
}

/// How strongly each frequency is present in an evenly sampled signal: its mean is taken off,
/// a Hann window is laid over it and it is padded to a power of two. Entry `k` belongs to the
/// frequency `k * rate / size`, where `size` is the second value returned; entries run up to
/// half the sampling rate. A sine of amplitude `a` gives a peak of about `a`.
pub fn amplitude_spectrum(signal: &[f64]) -> (Vec<f64>, usize) {
    let n = signal.len();
    if n < 4 {
        return (Vec::new(), 0);
    }
    let size = n.next_power_of_two();
    let mean = signal.iter().sum::<f64>() / n as f64;
    let mut re = vec![0.0; size];
    let mut window_sum = 0.0;
    for (i, value) in signal.iter().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos();
        window_sum += w;
        re[i] = (value - mean) * w;
    }
    let mut im = vec![0.0; size];
    transform(&mut re, &mut im, false);
    let scale = 2.0 / window_sum.max(f64::MIN_POSITIVE);
    let amplitudes = (0..=size / 2)
        .map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt() * scale)
        .collect();
    (amplitudes, size)
}

#[cfg(test)]
mod tests {
    use super::{amplitude_spectrum, cross_products};

    #[test]
    fn a_sine_shows_as_one_peak_of_its_amplitude() {
        let rate = 40.0;
        let signal: Vec<f64> = (0..400)
            .map(|i| 3.0 + 2.5 * (2.0 * std::f64::consts::PI * 6.0 * i as f64 / rate).sin())
            .collect();
        let (spectrum, size) = amplitude_spectrum(&signal);
        let (peak, amplitude) = spectrum
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .expect("a spectrum");
        let hz = peak as f64 * rate / size as f64;
        assert!((hz - 6.0).abs() < 0.2, "peak at {hz} Hz");
        assert!((amplitude - 2.5).abs() < 0.3, "amplitude {amplitude}");
    }

    #[test]
    fn matches_the_sum_written_out() {
        let x = [1.0, -2.0, 3.0, 0.5, 4.0];
        let y = [2.0, 1.0, -1.0];
        let got = cross_products(&x, &y, 8);
        for shift in -2i64..=4 {
            let mut want = 0.0;
            for (i, xv) in x.iter().enumerate() {
                let j = i as i64 - shift;
                if (0..y.len() as i64).contains(&j) {
                    want += xv * y[j as usize];
                }
            }
            let at = if shift >= 0 {
                shift as usize
            } else {
                (8 + shift) as usize
            };
            assert!(
                (got[at] - want).abs() < 1e-9,
                "shift {shift}: {} vs {want}",
                got[at]
            );
        }
    }
}
