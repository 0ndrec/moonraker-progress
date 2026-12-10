//! Draws the 32×32 tray icon: a tile filled from the left by progress, with the percentage in large digits,
//! and an amber dot in the top-right corner while the printer needs an operator.

use crate::moonraker::State;
use tray_icon::Icon;

const S: usize = 32;
const SCALE: usize = 4;

fn glyph(c: char) -> &'static [&'static str] {
    match c {
        '0' => &["###", "#.#", "#.#", "#.#", "###"],
        '1' => &[".#.", "##.", ".#.", ".#.", "###"],
        '2' => &["###", "..#", "###", "#..", "###"],
        '3' => &["###", "..#", "###", "..#", "###"],
        '4' => &["#.#", "#.#", "###", "..#", "..#"],
        '5' => &["###", "#..", "###", "..#", "###"],
        '6' => &["###", "#..", "###", "#.#", "###"],
        '7' => &["###", "..#", ".#.", ".#.", ".#."],
        '8' => &["###", "#.#", "###", "#.#", "###"],
        '9' => &["###", "#.#", "###", "..#", "###"],
        '-' => &["...", "...", "###", "...", "..."],
        '!' => &[".#.", ".#.", ".#.", "...", ".#."],
        'x' => &["#.#", "#.#", ".#.", "#.#", "#.#"],
        'v' => &["....#", "...##", "#.##.", "###..", ".#..."],
        'p' => &["##.##", "##.##", "##.##", "##.##", "##.##"],
        '%' => &["#...#", "...#.", "..#..", ".#...", "#...#"],
        _ => &["...", "...", "...", "...", "..."],
    }
}

fn color(state: State) -> [u8; 3] {
    match state {
        State::Printing => [0, 120, 212],
        State::Paused => [214, 140, 0],
        State::Complete => [16, 140, 60],
        State::Error | State::Cancelled | State::Fault => [196, 43, 28],
        State::Standby => [96, 96, 96],
        State::Offline => [60, 60, 60],
    }
}

const BADGE: [u8; 3] = [255, 176, 0];

/// `attention`: draw the "needs an operator" badge.
pub fn render(state: State, progress: f64, attention: bool) -> Icon {
    let mut px = pixels(state, progress);
    if attention {
        badge(&mut px);
    }
    Icon::from_rgba(px, S as u32, S as u32).expect("icon")
}

/// An amber dot with a dark outline over the top-right corner.
fn badge(px: &mut [u8]) {
    let (cx, cy, r) = (S as f64 - 6.5, 6.5, 6.5);
    for y in 0..14 {
        for x in S - 14..S {
            let d = ((x as f64 + 0.5 - cx).powi(2) + (y as f64 + 0.5 - cy).powi(2)).sqrt();
            let c = if d <= r - 1.5 {
                BADGE
            } else if d <= r {
                [20, 20, 20]
            } else {
                continue;
            };
            let i = (y * S + x) * 4;
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
}

fn pixels(state: State, progress: f64) -> Vec<u8> {
    let fill_w = match state {
        State::Printing | State::Paused => (progress * S as f64).round() as usize,
        _ => S,
    };
    let text = match state {
        State::Printing => format!("{}", ((progress * 100.0).floor() as u32).min(99)),
        State::Paused => "p".into(),
        State::Complete => "v".into(),
        State::Error | State::Cancelled | State::Fault => "!".into(),
        State::Standby => "-".into(),
        State::Offline => "x".into(),
    };
    tile(color(state), fill_w, &text)
}

/// App icon (for the notification source) as an .ico file.
pub fn app_icon_ico() -> Vec<u8> {
    let px = tile(color(State::Printing), S, "%");
    let n = S as u32;
    let mask_row = 4; // 32 px of 1-bit AND mask, padded to 4 bytes
    let img_size = n * n * 4 + mask_row * n;
    let mut ico = Vec::new();
    for v in [0u16, 1, 1] {
        ico.extend_from_slice(&v.to_le_bytes()); // ICONDIR: reserved, type=icon, count
    }
    ico.extend_from_slice(&[S as u8, S as u8, 0, 0]); // ICONDIRENTRY: w, h, colors, reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // planes
    ico.extend_from_slice(&32u16.to_le_bytes()); // bpp
    ico.extend_from_slice(&(40 + img_size).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes()); // offset
    // BITMAPINFOHEADER (height doubled for XOR + AND masks)
    ico.extend_from_slice(&40u32.to_le_bytes());
    ico.extend_from_slice(&(n as i32).to_le_bytes());
    ico.extend_from_slice(&(2 * n as i32).to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&32u16.to_le_bytes());
    ico.extend_from_slice(&0u32.to_le_bytes());
    ico.extend_from_slice(&img_size.to_le_bytes());
    ico.extend_from_slice(&[0; 16]);
    for y in (0..S).rev() {
        for x in 0..S {
            let i = (y * S + x) * 4;
            ico.extend_from_slice(&[px[i + 2], px[i + 1], px[i], px[i + 3]]);
        }
    }
    ico.resize(ico.len() + (mask_row * n) as usize, 0);
    ico
}

fn tile(fill: [u8; 3], fill_w: usize, text: &str) -> Vec<u8> {
    let mut px = vec![0u8; S * S * 4];
    let back = [48, 48, 52];

    // Rounded tile.
    let r = 5.0f64;
    for y in 0..S {
        for x in 0..S {
            let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
            let cx = fx.clamp(r, S as f64 - r);
            let cy = fy.clamp(r, S as f64 - r);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let a = (r + 0.5 - d).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let c = if x < fill_w { fill } else { back };
            let i = (y * S + x) * 4;
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], (a * 255.0) as u8]);
        }
    }

    draw_text(&mut px, text);
    px
}

fn draw_text(px: &mut [u8], text: &str) {
    let glyphs: Vec<_> = text.chars().map(glyph).collect();
    let gap = SCALE;
    let width: usize =
        glyphs.iter().map(|g| g[0].len() * SCALE).sum::<usize>() + gap * (glyphs.len().saturating_sub(1));
    let mut x0 = (S - width.min(S)) / 2;
    let y0 = (S - 5 * SCALE) / 2;
    for g in glyphs {
        for (gy, row) in g.iter().enumerate() {
            for (gx, ch) in row.chars().enumerate() {
                if ch != '#' {
                    continue;
                }
                for dy in 0..SCALE {
                    for dx in 0..SCALE {
                        let (x, y) = (x0 + gx * SCALE + dx, y0 + gy * SCALE + dy);
                        if x < S && y < S {
                            let i = (y * S + x) * 4;
                            px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                        }
                    }
                }
            }
        }
        x0 += g[0].len() * SCALE + gap;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(px: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * S + x) * 4;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    #[test]
    fn size_and_rounded_corners() {
        let px = pixels(State::Printing, 0.5);
        assert_eq!(px.len(), S * S * 4);
        assert_eq!(rgba(&px, 0, 0)[3], 0, "corner is transparent");
        assert_eq!(rgba(&px, 16, 1)[3], 255, "edge middle is opaque");
    }

    #[test]
    fn fill_follows_progress() {
        let blue = [0, 120, 212, 255];
        let back = [48, 48, 52, 255];
        // row 2 is above the digits
        let px = pixels(State::Printing, 0.25);
        assert_eq!(rgba(&px, 7, 2), blue);
        assert_eq!(rgba(&px, 8, 2), back);
        let px = pixels(State::Printing, 0.0);
        assert_eq!(rgba(&px, 5, 2), back);
        // finished/idle states are a solid tile
        let px = pixels(State::Complete, 0.0);
        assert_eq!(rgba(&px, 28, 2), [16, 140, 60, 255]);
    }

    #[test]
    fn digits_are_drawn() {
        let white = |px: &[u8]| (0..S * S).filter(|i| px[i * 4..i * 4 + 4] == [255; 4]).count();
        let p7 = pixels(State::Printing, 0.07);
        let p88 = pixels(State::Printing, 0.88);
        assert!(white(&p7) > 0 && white(&p88) > white(&p7));
        // 99 % is the maximum shown, 100 % would not fit
        assert_eq!(pixels(State::Printing, 1.0), pixels(State::Printing, 0.995));
        for st in [State::Paused, State::Complete, State::Error, State::Fault, State::Standby, State::Offline] {
            assert!(white(&pixels(st, 0.5)) > 0, "{st:?}");
        }
    }

    #[test]
    fn attention_badge() {
        let mut px = pixels(State::Complete, 1.0);
        badge(&mut px);
        assert_eq!(rgba(&px, S - 7, 6), [255, 176, 0, 255], "badge centre");
        assert_eq!(rgba(&px, 2, 28), [16, 140, 60, 255], "rest untouched");
        assert_eq!(pixels(State::Fault, 0.0), pixels(State::Error, 0.0));
    }

    #[test]
    fn ico_structure() {
        let ico = app_icon_ico();
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 1, 0]); // ICONDIR: icon, 1 image
        assert_eq!((ico[6], ico[7]), (32, 32));
        let size = u32::from_le_bytes(ico[14..18].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(ico[18..22].try_into().unwrap()) as usize;
        assert_eq!(offset, 22);
        assert_eq!(ico.len(), offset + size);
        assert_eq!(size, 40 + 32 * 32 * 4 + 32 * 4);
    }

    /// Saves sample icons (4× zoom) as BMP into ICON_PREVIEW_DIR.
    #[test]
    #[ignore]
    fn preview() {
        let dir = std::env::var("ICON_PREVIEW_DIR").unwrap_or(".".into());
        let cases = [
            (State::Printing, 0.07),
            (State::Printing, 0.42),
            (State::Printing, 0.88),
            (State::Paused, 0.5),
            (State::Complete, 1.0),
            (State::Error, 0.3),
            (State::Fault, 0.0),
            (State::Standby, 0.0),
            (State::Offline, 0.0),
        ];
        let z = 4;
        let (w, h) = (S * z * cases.len() + 8 * (cases.len() - 1), S * z);
        let mut img = vec![[255u8, 255, 255]; w * h];
        for (k, (st, p)) in cases.iter().enumerate() {
            let mut px = pixels(*st, *p);
            if matches!(st, State::Complete | State::Paused) {
                badge(&mut px);
            }
            for y in 0..S * z {
                for x in 0..S * z {
                    let i = ((y / z) * S + x / z) * 4;
                    let a = px[i + 3] as u32;
                    let o = &mut img[y * w + k * (S * z + 8) + x];
                    for c in 0..3 {
                        o[c] = ((px[i + c] as u32 * a + o[c] as u32 * (255 - a)) / 255) as u8;
                    }
                }
            }
        }
        let row = (w * 3 + 3) & !3;
        let mut bmp = Vec::new();
        let size = 54 + row * h;
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(size as u32).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(w as i32).to_le_bytes());
        bmp.extend_from_slice(&(h as i32).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        for y in (0..h).rev() {
            let start = bmp.len();
            for x in 0..w {
                let [r, g, b] = img[y * w + x];
                bmp.extend_from_slice(&[b, g, r]);
            }
            bmp.resize(start + row, 0);
        }
        std::fs::write(format!("{dir}/icons_preview.bmp"), bmp).unwrap();
    }
}
