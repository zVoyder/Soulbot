//! Dedicated no-network DFN3 frame worker. See PROTOCOL.md.
use df::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::{ArrayView2, ArrayViewMut2};
use std::io::{self, Read, Write};
use std::path::PathBuf;

const FRAME: usize = 480;
const MAX_BATCH: usize = 4;
const READY: &[u8; 8] = b"SDFN\x01\0\0\0";

fn filter(params: &DfParams) -> Result<DfTract, Box<dyn std::error::Error>> {
    let model = DfTract::new(
        params.clone(),
        &RuntimeParams::default_with_ch(1)
            .with_atten_lim(30.)
            .with_thresholds(-100., 100., 100.),
    )?;
    if (model.hop_size, model.sr, model.lookahead) != (FRAME, 48_000, 2) {
        return Err("unsupported DFN model".into());
    }
    Ok(model)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or("model path required")?);
    if args.next().is_some() || !path.is_absolute() {
        return Err("expected exactly one absolute model path".into());
    }
    // The host validates the pinned archive before launch. The worker never
    // fetches assets, opens an audio device, or logs frame contents.
    let params = DfParams::new(path)?;
    let mut model = filter(&params)?;
    let (mut input, mut output) = (io::stdin().lock(), io::stdout().lock());
    output.write_all(READY)?;
    output.flush()?;
    let mut command = [0u8; 2];
    let mut wire = [0u8; FRAME * 4 * MAX_BATCH];
    let mut enhanced = [0u8; FRAME * 4 * MAX_BATCH];
    let mut x = [0f32; FRAME];
    let mut y = [0f32; FRAME];
    loop {
        if input.read(&mut command[..1])? == 0 { return Ok(()); }
        input.read_exact(&mut command[1..])?;
        match command {
            [1, count @ 1..=4] => {
                let size = count as usize * FRAME * 4;
                input.read_exact(&mut wire[..size])?;
                // Validate entire batch before changing filter state.
                for raw in wire[..size].chunks_exact(4) {
                    if !f32::from_le_bytes(raw.try_into()?).is_finite() {
                        return Err("nonfinite audio".into());
                    }
                }
                for (src, dst) in wire[..size]
                    .chunks_exact(FRAME * 4)
                    .zip(enhanced[..size].chunks_exact_mut(FRAME * 4))
                {
                    for (s, raw) in x.iter_mut().zip(src.chunks_exact(4)) {
                        *s = f32::from_le_bytes(raw.try_into()?).clamp(-1., 1.);
                    }
                    model.process(
                        ArrayView2::from_shape((1, FRAME), &x)?,
                        ArrayViewMut2::from_shape((1, FRAME), &mut y)?,
                    )?;
                    for (s, raw) in y.iter().zip(dst.chunks_exact_mut(4)) {
                        if !s.is_finite() { return Err("nonfinite output".into()); }
                        raw.copy_from_slice(&s.clamp(-1., 1.).to_le_bytes());
                    }
                }
                output.write_all(&command)?;
                output.write_all(&enhanced[..size])?;
                output.flush()?;
            }
            [2, 0] => {
                // Recreate all recurrent and spectral state; do not depend on
                // upstream clone semantics for cross-session isolation.
                model = filter(&params)?;
                wire.fill(0); enhanced.fill(0); x.fill(0.); y.fill(0.);
                output.write_all(&command)?;
                output.flush()?;
            }
            [3, 0] => return Ok(()),
            _ => return Err("invalid command".into()),
        }
    }
}
