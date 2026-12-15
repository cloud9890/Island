//! Module `src/spectrum.rs` — Audio spectrum FFT/band smoothing for Liquid visualizer.

pub fn compute_smoothed_bands(samples: &[f32], num_bands: usize) -> Vec<f32> {
    if samples.is_empty() || num_bands == 0 {
        return vec![0.0; num_bands];
    }
    let chunk = (samples.len() / num_bands).max(1);
    (0..num_bands)
        .map(|b| {
            let start = b * chunk;
            let end = (start + chunk).min(samples.len());
            let slice = &samples[start..end];
            let rms = (slice.iter().map(|s| s * s).sum::<f32>() / slice.len() as f32).sqrt();
            (rms * 3.5).clamp(0.0, 1.0)
        })
        .collect()
}
