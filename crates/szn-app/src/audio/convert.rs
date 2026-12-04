//! From a track's samples to the output's: a windowed-sinc resampler when the device does not take the track's rate,
//! then the track's channels laid onto the device's.

/// Zero crossings of the sinc on each side: the filter's length, and so its steepness.
const ZERO_CROSSINGS: f64 = 40.0;
/// The passband edge, as a part of the lower rate's Nyquist frequency.
const PASSBAND: f64 = 0.96;
/// The Kaiser window's beta: about 90 dB of stopband.
const BETA: f64 = 9.0;
/// Phases kept at most (rates whose ratio needs more round to the nearest of these).
const MAX_PHASES: u64 = 4096;

/// A track's samples on their way to the output.
pub struct Convert {
    in_ch: usize,
    out_ch: usize,
    rs: Option<Resampler>,
    tmp: Vec<f32>,
}

impl Convert {
    pub fn new(in_rate: u32, out_rate: u32, in_ch: usize, out_ch: usize) -> Self {
        let rs = (in_rate != out_rate).then(|| Resampler::new(in_rate, out_rate, in_ch));
        Self { in_ch, out_ch, rs, tmp: Vec::new() }
    }

    /// Takes interleaved samples of the track and appends the output's to `out`.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        match &mut self.rs {
            Some(rs) => {
                self.tmp.clear();
                rs.push(input, &mut self.tmp);
                map_channels(&self.tmp, self.in_ch, self.out_ch, out);
            }
            None => map_channels(input, self.in_ch, self.out_ch, out),
        }
    }

    /// The end of the track: what the resampler still holds.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        if let Some(rs) = &mut self.rs {
            self.tmp.clear();
            rs.finish(&mut self.tmp);
            map_channels(&self.tmp, self.in_ch, self.out_ch, out);
        }
    }
}

/// Lays `in_ch` interleaved channels onto `out_ch`: mono to the first two, stereo to the first two (the rest
/// silent), anything to mono as the average.
pub fn map_channels(input: &[f32], in_ch: usize, out_ch: usize, out: &mut Vec<f32>) {
    if in_ch == out_ch {
        out.extend_from_slice(input);
        return;
    }
    let frames = input.len() / in_ch;
    out.reserve(frames * out_ch);
    for f in input.chunks_exact(in_ch) {
        if out_ch == 1 {
            out.push(f.iter().sum::<f32>() / in_ch as f32);
        } else if in_ch == 1 {
            out.extend_from_slice(&[f[0], f[0]]);
            out.extend(std::iter::repeat_n(0.0, out_ch - 2));
        } else {
            let n = in_ch.min(out_ch);
            out.extend_from_slice(&f[..n]);
            out.extend(std::iter::repeat_n(0.0, out_ch - n));
        }
    }
}

/// A polyphase windowed-sinc resampler: output frame `n` is the input at time `n × in / out`, interpolated with a
/// Kaiser-windowed sinc cut off below the lower rate's Nyquist frequency.
pub struct Resampler {
    ch: usize,
    in_rate: u64,
    out_rate: u64,
    /// Phases of the table, and whether they are exact (the rates' ratio needs no more than `MAX_PHASES`).
    phases: u64,
    exact: bool,
    /// Half the taps: an output needs the inputs `idx - half + 1 ..= idx + half`.
    half: usize,
    /// `phases` rows of `2 × half` coefficients.
    table: Vec<f32>,
    /// Input frames kept, interleaved; `hist[0]` is input frame `hist_start`.
    hist: Vec<f32>,
    hist_start: i64,
    n_out: u64,
    n_in: u64,
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32, ch: usize) -> Self {
        let (in_rate, out_rate) = (u64::from(in_rate.max(1)), u64::from(out_rate.max(1)));
        let g = gcd(in_rate, out_rate);
        let exact = out_rate / g <= MAX_PHASES;
        let phases = if exact { out_rate / g } else { MAX_PHASES };
        // The cut-off in cycles per input sample.
        let fc = 0.5 * (out_rate as f64 / in_rate as f64).min(1.0) * PASSBAND;
        let reach = ZERO_CROSSINGS / (2.0 * fc);
        let half = reach.ceil() as usize;
        let taps = 2 * half;
        let i0b = bessel_i0(BETA);
        let mut table = vec![0f32; phases as usize * taps];
        for p in 0..phases as usize {
            let frac = p as f64 / phases as f64;
            let row = &mut table[p * taps..(p + 1) * taps];
            let mut sum = 0.0;
            let mut tmp = vec![0f64; taps];
            for (j, c) in tmp.iter_mut().enumerate() {
                let t = frac + (half as f64 - 1.0 - j as f64);
                let u = t / reach;
                *c = if u.abs() >= 1.0 {
                    0.0
                } else {
                    let x = 2.0 * fc * t;
                    let sinc = if x.abs() < 1e-12 {
                        1.0
                    } else {
                        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                    };
                    2.0 * fc * sinc * bessel_i0(BETA * (1.0 - u * u).sqrt()) / i0b
                };
                sum += *c;
            }
            // Each phase passes DC unchanged, so the gain does not ripple from one output to the next.
            for (r, c) in row.iter_mut().zip(tmp) {
                *r = (c / sum) as f32;
            }
        }
        let lead = half - 1;
        Self {
            ch,
            in_rate,
            out_rate,
            phases,
            exact,
            half,
            table,
            hist: vec![0.0; lead * ch],
            hist_start: -(lead as i64),
            n_out: 0,
            n_in: 0,
        }
    }

    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.hist.extend_from_slice(input);
        self.n_in += (input.len() / self.ch) as u64;
        self.emit(out, None);
    }

    /// The end of the input: the outputs up to its length (`in` frames make `ceil(in × out / in_rate)`).
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let total = (u128::from(self.n_in) * u128::from(self.out_rate)).div_ceil(u128::from(self.in_rate)) as u64;
        self.hist.extend(std::iter::repeat_n(0.0, (self.half + 1) * self.ch));
        self.emit(out, Some(total));
    }

    fn emit(&mut self, out: &mut Vec<f32>, total: Option<u64>) {
        let ch = self.ch;
        let taps = 2 * self.half;
        let have = self.hist.len() / ch;
        let last = self.hist_start + have as i64 - 1;
        loop {
            if total.is_some_and(|t| self.n_out >= t) {
                break;
            }
            let num = u128::from(self.n_out) * u128::from(self.in_rate);
            let idx = (num / u128::from(self.out_rate)) as i64;
            if idx + self.half as i64 > last {
                break;
            }
            let rem = (num % u128::from(self.out_rate)) as u64;
            let phase = if self.exact {
                rem / (self.out_rate / self.phases)
            } else {
                ((u128::from(rem) * u128::from(self.phases) + u128::from(self.out_rate / 2))
                    / u128::from(self.out_rate))
                .min(u128::from(self.phases - 1)) as u64
            } as usize;
            let coef = &self.table[phase * taps..(phase + 1) * taps];
            let base = (idx - self.half as i64 + 1 - self.hist_start) as usize;
            let window = &self.hist[base * ch..(base + taps) * ch];
            match ch {
                1 => out.push(window.iter().zip(coef).map(|(s, c)| s * c).sum()),
                2 => {
                    let (mut l, mut r) = (0f32, 0f32);
                    for (f, c) in window.as_chunks::<2>().0.iter().zip(coef) {
                        l += f[0] * c;
                        r += f[1] * c;
                    }
                    out.extend_from_slice(&[l, r]);
                }
                _ => {
                    for c in 0..ch {
                        out.push(window.chunks_exact(ch).zip(coef).map(|(f, k)| f[c] * k).sum());
                    }
                }
            }
            self.n_out += 1;
        }
        // Drop the inputs no later output needs, now and then.
        let next = (u128::from(self.n_out) * u128::from(self.in_rate) / u128::from(self.out_rate)) as i64;
        let keep_from = next - self.half as i64 + 1;
        let drop = (keep_from - self.hist_start).max(0) as usize;
        if drop >= 8192 || (drop > 0 && drop * 2 >= have) {
            let drop = drop.min(have);
            self.hist.drain(..drop * ch);
            self.hist_start += drop as i64;
        }
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The modified Bessel function of the first kind, order 0 (for the Kaiser window).
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, half) = (1.0, 1.0, x / 2.0);
    for k in 1..64 {
        term *= half / k as f64;
        let t2 = term * term;
        sum += t2;
        if t2 < sum * 1e-17 {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f64, frames: usize, amp: f32) -> Vec<f32> {
        (0..frames)
            .map(|i| amp * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin() as f32)
            .collect()
    }

    /// The amplitude of `freq` in `x` (a single-bin DFT over whole periods' worth of samples).
    fn level(x: &[f32], rate: u32, freq: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, s) in x.iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate);
            re += f64::from(*s) * a.cos();
            im += f64::from(*s) * a.sin();
        }
        2.0 * (re * re + im * im).sqrt() / x.len() as f64
    }

    fn run(input: &[f32], in_rate: u32, out_rate: u32, piece: usize) -> Vec<f32> {
        let mut rs = Resampler::new(in_rate, out_rate, 1);
        let mut out = Vec::new();
        for c in input.chunks(piece) {
            rs.push(c, &mut out);
        }
        rs.finish(&mut out);
        out
    }

    #[test]
    fn keeps_tones_and_length() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (96_000, 48_000), (192_000, 44_100), (88_200, 96_000)] {
            let frames = from as usize;
            let out = run(&sine(from, 1000.0, frames, 0.5), from, to, 777);
            assert_eq!(out.len(), to as usize, "{from} -> {to}");
            // A second of a 1 kHz tone at half scale stays one, away from the edges.
            let mid = &out[to as usize / 4..to as usize / 4 + to as usize / 2];
            let l = level(mid, to, 1000.0);
            assert!((l - 0.5).abs() < 0.005, "{from} -> {to}: level {l}");
            // Its samples are where the tone puts them (no delay).
            let want = sine(to, 1000.0, to as usize, 0.5);
            let err = mid.iter().zip(&want[to as usize / 4..]).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(err < 0.002, "{from} -> {to}: off by {err}");
        }
    }

    #[test]
    fn removes_what_the_lower_rate_cannot_hold() {
        // 30 kHz at 96 kHz, down to 48 kHz: it would fold to 18 kHz.
        let out = run(&sine(96_000, 30_000.0, 96_000, 0.5), 96_000, 48_000, 4096);
        let mid = &out[12_000..36_000];
        assert!(level(mid, 48_000, 18_000.0) < 0.5e-4, "aliased: {}", level(mid, 48_000, 18_000.0));
        // 20 kHz passes.
        let out = run(&sine(96_000, 20_000.0, 96_000, 0.5), 96_000, 48_000, 4096);
        assert!((level(&out[12_000..36_000], 48_000, 20_000.0) - 0.5).abs() < 0.03);
    }

    #[test]
    fn maps_channels() {
        let mut out = Vec::new();
        map_channels(&[0.1, 0.2], 1, 2, &mut out);
        assert_eq!(out, [0.1, 0.1, 0.2, 0.2]);
        out.clear();
        map_channels(&[0.1, 0.3], 2, 1, &mut out);
        assert!((out[0] - 0.2).abs() < 1e-7);
        out.clear();
        map_channels(&[0.1, 0.2], 2, 6, &mut out);
        assert_eq!(out, [0.1, 0.2, 0.0, 0.0, 0.0, 0.0]);
        let mut c = Convert::new(44_100, 44_100, 2, 2);
        out.clear();
        c.push(&[0.5, -0.5], &mut out);
        c.finish(&mut out);
        assert_eq!(out, [0.5, -0.5]);
    }
}
