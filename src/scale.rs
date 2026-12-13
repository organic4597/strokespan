use crate::session::RawFrame;

// Sample pixel centers; 8-bit fractions keep the weighted channel sum within u32.
fn axis(i: usize, src: usize, dst: usize) -> (usize, usize, u32) {
    let fp = ((2 * i + 1) * src * 128 / dst)
        .saturating_sub(128)
        .min((src - 1) * 256);
    let low = fp >> 8;
    (low, (low + 1).min(src - 1), (fp & 255) as u32)
}

pub(crate) fn scale_bgra<'a>(raw: &'a RawFrame, out: &'a mut Vec<u8>) -> Option<&'a [u8]> {
    let (w, h) = (usize::from(raw.width), usize::from(raw.height));
    let (sw, sh, linear) = raw.source.unwrap_or((raw.width, raw.height, false));
    let (sw, sh) = (usize::from(sw), usize::from(sh));
    let src = &raw.pixels;
    if w == 0 || h == 0 || w > sw || h > sh || sw.checked_mul(sh)?.checked_mul(4)? != src.len() {
        return None;
    }
    if (w, h) == (sw, sh) {
        return Some(src);
    }
    out.resize(w * h * 4, 0);
    if !linear {
        for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
            let offset = y * sh / h * sw;
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let pos = (offset + x * sw / w) * 4;
                pixel.copy_from_slice(&src[pos..pos + 4]);
            }
        }
        return Some(out);
    }
    let columns: Vec<_> = (0..w).map(|x| axis(x, sw, w)).collect();
    for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
        let (top, bottom, fy) = axis(y, sh, h);
        let a = &src[top * sw * 4..][..sw * 4];
        let b = &src[bottom * sw * 4..][..sw * 4];
        for (pixel, &(left, right, fx)) in row.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
            for (c, channel) in pixel[..3].iter_mut().enumerate() {
                let mix = |line: &[u8]| {
                    u32::from(line[4 * left + c]) * (256 - fx) + u32::from(line[4 * right + c]) * fx
                };
                *channel = ((mix(a) * (256 - fy) + mix(b) * fy + 32768) >> 16) as u8;
            }
            pixel[3] = 255;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_centered_and_packed() {
        let mut tmp = vec![];
        let mut raw = RawFrame {
            pixels: [0, 255, 255, 0]
                .into_iter()
                .flat_map(|v| [v, v, v, 255])
                .collect(),
            width: 1,
            height: 1,
            source: Some((2, 2, true)),
            quality: 80,
            chroma_444: false,
        };
        assert_eq!(scale_bgra(&raw, &mut tmp).unwrap(), &[128, 128, 128, 255]);
        raw.source = Some((1, 4, true));
        assert_eq!(scale_bgra(&raw, &mut tmp).unwrap(), &[255; 4]);
        raw.source = Some((2, 2, false));
        assert_eq!(scale_bgra(&raw, &mut tmp).unwrap(), &[0, 0, 0, 255]);
        raw.source = None;
        raw.pixels.truncate(4);
        assert_eq!(
            scale_bgra(&raw, &mut tmp).unwrap().as_ptr(),
            raw.pixels.as_ptr()
        );
        raw.pixels.pop();
        assert!(scale_bgra(&raw, &mut tmp).is_none());
    }
}
