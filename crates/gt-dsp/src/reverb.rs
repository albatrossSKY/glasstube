/// Lightweight stereo Schroeder / Freeverb room reverb for live "Slowed + Reverb" playback.
///
/// Uses 4 parallel damped comb filters + 2 series all-pass filters per channel with stereo delay
/// offset and zero heap allocations during audio processing.
#[derive(Debug, Clone)]
pub struct StereoReverb {
    combs_l: [CombFilter; 4],
    combs_r: [CombFilter; 4],
    allpasses_l: [AllpassFilter; 2],
    allpasses_r: [AllpassFilter; 2],
    room: f32,
    mix: f32,
}

#[derive(Debug, Clone)]
struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
}

impl CombFilter {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(16)],
            idx: 0,
            filter_store: 0.0,
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
        self.filter_store = 0.0;
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * (1.0 - damp) + self.filter_store * damp;
        self.buf[self.idx] = input + self.filter_store * feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

#[derive(Debug, Clone)]
struct AllpassFilter {
    buf: Vec<f32>,
    idx: usize,
}

impl AllpassFilter {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(8)],
            idx: 0,
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let bufout = self.buf[self.idx];
        let out = -input + bufout;
        self.buf[self.idx] = input + bufout * 0.5;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

impl StereoReverb {
    pub fn new(sample_rate: u32) -> Self {
        let scale = sample_rate.max(8_000) as f32 / 44_100.0;
        let scaled = |n: usize| ((n as f32 * scale).round() as usize).max(16);
        let spread = scaled(23);

        Self {
            combs_l: [
                CombFilter::new(scaled(1116)),
                CombFilter::new(scaled(1188)),
                CombFilter::new(scaled(1277)),
                CombFilter::new(scaled(1356)),
            ],
            combs_r: [
                CombFilter::new(scaled(1116) + spread),
                CombFilter::new(scaled(1188) + spread),
                CombFilter::new(scaled(1277) + spread),
                CombFilter::new(scaled(1356) + spread),
            ],
            allpasses_l: [
                AllpassFilter::new(scaled(556)),
                AllpassFilter::new(scaled(441)),
            ],
            allpasses_r: [
                AllpassFilter::new(scaled(556) + spread),
                AllpassFilter::new(scaled(441) + spread),
            ],
            room: 0.76,
            mix: 0.0,
        }
    }

    pub fn set_params(&mut self, mix: f32, room: f32) {
        self.mix = mix.clamp(0.0, 1.0);
        self.room = room.clamp(0.10, 0.96);
    }

    pub fn reset(&mut self) {
        for c in &mut self.combs_l {
            c.reset();
        }
        for c in &mut self.combs_r {
            c.reset();
        }
        for a in &mut self.allpasses_l {
            a.reset();
        }
        for a in &mut self.allpasses_r {
            a.reset();
        }
    }

    #[inline]
    pub fn process_stereo(&mut self, l: f32, r: f32) -> (f32, f32) {
        if self.mix <= 0.002 {
            return (l, r);
        }

        let input = (l + r) * 0.14;
        let feedback = 0.50 + self.room * 0.44;
        let damp = 0.25;

        let mut wet_l = 0.0f32;
        let mut wet_r = 0.0f32;
        for c in &mut self.combs_l {
            wet_l += c.process(input, feedback, damp);
        }
        for c in &mut self.combs_r {
            wet_r += c.process(input, feedback, damp);
        }
        for a in &mut self.allpasses_l {
            wet_l = a.process(wet_l);
        }
        for a in &mut self.allpasses_r {
            wet_r = a.process(wet_r);
        }

        let dry = 1.0 - self.mix * 0.55;
        let wet = self.mix * 0.85;
        (l * dry + wet_l * wet, r * dry + wet_r * wet)
    }
}
