#![allow(dead_code)]

//! Minimal CELT FFT primitives for decoder path.
//!
//! This module intentionally implements only the inverse transform behavior
//! needed by the decoder. It follows the libopus scaling convention where the
//! inverse FFT is unscaled and the forward path applies `1/N`.

use core::f32::consts::PI;

/// Complex number used by CELT FFT/MDCT primitives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Complex32 {
    /// Real component.
    pub re: f32,
    /// Imaginary component.
    pub im: f32,
}

impl Complex32 {
    /// Create a complex value from real and imaginary parts.
    ///
    /// Params: `re` is the real component, `im` is the imaginary component.
    /// Returns: a new `Complex32`.
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }
}

/// Inverse-only FFT plan for CELT decoder usage.
#[derive(Debug, Clone)]
pub(crate) struct KissFft {
    nfft: usize,
    inv_twiddles: Vec<Complex32>,
}

impl KissFft {
    /// Build an inverse FFT plan with runtime twiddle generation.
    ///
    /// Params: `nfft` is the FFT size.
    /// Returns: a plan containing precomputed inverse twiddles.
    pub fn new(nfft: usize) -> Self {
        let mut inv_twiddles = Vec::with_capacity(nfft);
        for k in 0..nfft {
            let phase = 2.0 * PI * (k as f32) / (nfft as f32);
            inv_twiddles.push(Complex32::new(phase.cos(), phase.sin()));
        }
        Self { nfft, inv_twiddles }
    }

    /// Return FFT size configured in this plan.
    ///
    /// Params: none.
    /// Returns: number of points in the transform.
    pub fn len(&self) -> usize {
        self.nfft
    }

    /// Compute unscaled inverse FFT.
    ///
    /// Params: `input` is frequency-domain complex spectrum, `output` is
    /// destination time-domain buffer and must have length `self.len()`.
    /// Returns: `Ok(())` on success, otherwise a static validation error.
    pub fn ifft(&self, input: &[Complex32], output: &mut [Complex32]) -> Result<(), &'static str> {
        if input.len() != self.nfft || output.len() != self.nfft {
            return Err("kiss_fft length mismatch");
        }
        for out in output.iter_mut() {
            *out = Complex32::new(0.0, 0.0);
        }
        for (n, out) in output.iter_mut().enumerate() {
            let mut acc_re = 0.0f32;
            let mut acc_im = 0.0f32;
            for (k, xk) in input.iter().enumerate() {
                let tw = self.inv_twiddles[(k * n) % self.nfft];
                acc_re += xk.re * tw.re - xk.im * tw.im;
                acc_im += xk.re * tw.im + xk.im * tw.re;
            }
            *out = Complex32::new(acc_re, acc_im);
        }
        Ok(())
    }

    /// Compute unscaled forward FFT.
    ///
    /// Params: `input` is time-domain complex vector, `output` is destination
    /// frequency-domain buffer and must have length `self.len()`.
    /// Returns: `Ok(())` on success, otherwise a static validation error.
    pub fn fft(&self, input: &[Complex32], output: &mut [Complex32]) -> Result<(), &'static str> {
        if input.len() != self.nfft || output.len() != self.nfft {
            return Err("kiss_fft length mismatch");
        }
        for out in output.iter_mut() {
            *out = Complex32::new(0.0, 0.0);
        }
        for (n, out) in output.iter_mut().enumerate() {
            let mut acc_re = 0.0f32;
            let mut acc_im = 0.0f32;
            for (k, xk) in input.iter().enumerate() {
                let tw = self.inv_twiddles[(k * n) % self.nfft];
                // Conjugate inverse twiddle gives forward phase.
                acc_re += xk.re * tw.re + xk.im * tw.im;
                acc_im += -xk.re * tw.im + xk.im * tw.re;
            }
            *out = Complex32::new(acc_re, acc_im);
        }
        Ok(())
    }
}

/// Compute forward DFT on flat interleaved complex buffers.
///
/// Params: `input`/`output` are `[re0, im0, re1, im1, ...]` and `n` is the
/// number of complex samples.
/// Returns: nothing; writes the forward transform to `output`.
pub(crate) fn flat_fft_forward(input: &[f32], output: &mut [f32], n: usize) {
    assert!(input.len() >= 2 * n && output.len() >= 2 * n);
    // psconnector patch: this was a direct O(n²) DFT (in f64), most of the audio decoding time (~87 %).
    // An FFT plan per size (cached per thread) gives the same transform in O(n log n).
    PLANS.with(|plans| {
        let mut plans = plans.borrow_mut();
        let at = match plans.iter().position(|(size, _, _)| *size == n) {
            Some(at) => at,
            None => {
                let fft = rustfft::FftPlanner::<f32>::new().plan_fft_forward(n);
                let scratch = vec![rustfft::num_complex::Complex32::new(0.0, 0.0); fft.get_inplace_scratch_len()];
                plans.push((n, fft, scratch));
                plans.len() - 1
            }
        };
        let (_, fft, scratch) = &mut plans[at];
        let mut buf: Vec<rustfft::num_complex::Complex32> =
            input[..2 * n].chunks_exact(2).map(|c| rustfft::num_complex::Complex32::new(c[0], c[1])).collect();
        fft.process_with_scratch(&mut buf, scratch);
        for (k, c) in buf.iter().enumerate() {
            output[2 * k] = c.re;
            output[2 * k + 1] = c.im;
        }
    });
}

/// (size, plan, scratch) for the sizes seen so far (a handful per stream).
type Plans = Vec<(usize, std::sync::Arc<dyn rustfft::Fft<f32>>, Vec<rustfft::num_complex::Complex32>)>;

std::thread_local! {
    static PLANS: std::cell::RefCell<Plans> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod tests {
    use super::{Complex32, KissFft};

    /// psconnector patch: the table-driven transform gives what the original per-element sin_cos loop gave.
    #[test]
    fn flat_fft_forward_matches_the_original_loop() {
        for n in [60usize, 120, 240, 480] {
            let input: Vec<f32> = (0..2 * n).map(|i| ((i * 7919) % 2003) as f32 / 1001.0 - 1.0).collect();
            let mut fast = vec![0.0f32; 2 * n];
            super::flat_fft_forward(&input, &mut fast, n);
            let mut worst = 0.0f32;
            let mut peak = 0.0f32;
            for k in 0..n {
                let (mut re, mut im) = (0.0f64, 0.0f64);
                for j in 0..n {
                    let angle = -2.0 * core::f32::consts::PI as f64 * (k as f64) * (j as f64) / (n as f64);
                    let (s, c) = angle.sin_cos();
                    let (a, b) = (input[2 * j] as f64, input[2 * j + 1] as f64);
                    re += a * c - b * s;
                    im += a * s + b * c;
                }
                worst = worst.max((fast[2 * k] - re as f32).abs()).max((fast[2 * k + 1] - im as f32).abs());
                peak = peak.max((re as f32).abs()).max((im as f32).abs());
            }
            assert!(worst <= peak * 1e-4, "n={n}: off by {worst} (peak {peak})");
        }
    }
    use core::f32::consts::PI;

    /// Compute libopus-style forward DFT with `1/N` scaling for tests.
    ///
    /// Params: `input` is time-domain complex vector.
    /// Returns: scaled frequency-domain vector.
    fn forward_scaled(input: &[Complex32]) -> Vec<Complex32> {
        let n = input.len();
        let mut out = vec![Complex32::new(0.0, 0.0); n];
        for (k, yk) in out.iter_mut().enumerate() {
            let mut acc_re = 0.0f32;
            let mut acc_im = 0.0f32;
            for (n_idx, xn) in input.iter().enumerate() {
                let phase = -2.0 * PI * (k as f32) * (n_idx as f32) / (n as f32);
                let c = phase.cos();
                let s = phase.sin();
                acc_re += xn.re * c - xn.im * s;
                acc_im += xn.re * s + xn.im * c;
            }
            *yk = Complex32::new(acc_re / (n as f32), acc_im / (n as f32));
        }
        out
    }

    #[test]
    fn ifft_roundtrip_matches_input() {
        let n = 60usize;
        let fft = KissFft::new(n);
        let mut input = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f32 / n as f32;
            input.push(Complex32::new(
                (2.0 * PI * 3.0 * t).sin(),
                (2.0 * PI * 5.0 * t).cos(),
            ));
        }
        let freq = forward_scaled(&input);
        let mut recon = vec![Complex32::new(0.0, 0.0); n];
        fft.ifft(&freq, &mut recon).expect("ifft must succeed");
        for (a, b) in input.iter().zip(recon.iter()) {
            assert!(
                (a.re - b.re).abs() < 2e-5,
                "re mismatch: {} vs {}",
                a.re,
                b.re
            );
            assert!(
                (a.im - b.im).abs() < 2e-5,
                "im mismatch: {} vs {}",
                a.im,
                b.im
            );
        }
    }
}
