//! The board in the hue of a colour (apps/web/src/theme.ts): each of its colours keeps its lightness, and takes on the
//! tint's hue in OKLCH.

use crate::model::Profile;

/// Lightness, chroma and hue (in degrees).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lch {
    l: f64,
    c: f64,
    h: f64,
}

/// The board's grounds are nearly grey: they take more of a tint's colour than they have of their own.
const GAIN: f64 = 2.5;

fn to_linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(v: f64) -> f64 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn oklch(rgb: u32) -> Lch {
    let part = |by: u32| to_linear(f64::from((rgb >> by) & 255) / 255.0);
    let (r, g, b) = (part(16), part(8), part(0));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let a = 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s;
    let k = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s;
    Lch { l: 0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s, c: a.hypot(k), h: k.atan2(a).to_degrees().rem_euclid(360.0) }
}

fn linear(Lch { l, c, h }: Lch) -> [f64; 3] {
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let cube = |v: f64| v * v * v;
    let (l, m, s) = (
        cube(l + 0.396_337_777_4 * a + 0.215_803_757_3 * b),
        cube(l - 0.105_561_345_8 * a - 0.063_854_172_8 * b),
        cube(l - 0.089_484_177_5 * a - 1.291_485_548 * b),
    );
    [
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
    ]
}

/// The colour, less strong where a screen has none so strong.
fn rgb(of: Lch) -> u32 {
    let fits = |c: f64| linear(Lch { c, ..of }).iter().all(|v| (-1e-4..=1.0 + 1e-4).contains(v));
    let mut c = of.c;
    if !fits(c) {
        let mut low = 0.0;
        for _ in 0..20 {
            let mid = (low + c) / 2.0;
            if fits(mid) { low = mid } else { c = mid }
        }
        c = low;
    }
    linear(Lch { c, ..of }).iter().fold(0, |all, v| all << 8 | (from_linear(v.clamp(0.0, 1.0)) * 255.0).round() as u32)
}

/// `stock`, a colour of the board whose accent is `accent`, in the hue of `tint`. `strong` for one that is an accent.
pub fn tinted(stock: u32, accent: u32, tint: u32, strong: bool) -> u32 {
    let (own, accent, tint) = (oklch(stock), oklch(accent), oklch(tint));
    let c = if strong { tint.c * (own.c / accent.c) } else { own.c * GAIN * (tint.c / accent.c).min(1.0) };
    rgb(Lch { l: own.l, c, h: tint.h })
}

/// `#rrggbb` as a number.
pub fn parse(hex: &str) -> Option<u32> {
    let digits = hex.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
    u32::from_str_radix(digits, 16).ok()
}

/// The tint of the profiles called `name`: this host's own first.
pub fn of_profile(profiles: &[Profile], name: &str, local: Option<&str>) -> Option<u32> {
    let mut named: Vec<&Profile> = profiles.iter().filter(|p| p.name == name).collect();
    named.sort_by_key(|p| Some(p.host_id.as_str()) != local);
    named.into_iter().find_map(|p| parse(p.tint.as_deref()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_goes_through_oklch_and_back() {
        for c in [0x7c_7cf8, 0x0b_0b0e, 0xe6_e6ec, 0xff_0000, 0x00_ff00] {
            assert_eq!(rgb(oklch(c)), c, "{c:06x}");
        }
    }

    #[test]
    fn a_tint_gives_its_hue_and_keeps_how_light_things_are() {
        // The accent becomes the tint's hue with the tint's own strength.
        let green = 0x34_d399;
        let accent = tinted(0x7c_7cf8, 0x7c_7cf8, green, true);
        let (was, is, tint) = (oklch(0x7c_7cf8), oklch(accent), oklch(green));
        assert!((was.l - is.l).abs() < 0.01 && (is.h - tint.h).abs() < 2.0, "{accent:06x}");
        let ground = tinted(0x0b_0b0e, 0x7c_7cf8, green, false);
        assert!((oklch(ground).l - oklch(0x0b_0b0e).l).abs() < 0.01 && ground != 0x0b_0b0e);
        // A grey takes the board's own colour away.
        let grey = tinted(0x1c_1c25, 0x7c_7cf8, 0x80_8080, false);
        assert!(oklch(grey).c < 0.002, "{grey:06x}");
    }

    #[test]
    fn a_profiles_tint_is_this_hosts_first() {
        let p = |host: &str, tint: Option<&str>| Profile { host_id: host.into(), name: "Work".into(), tint: tint.map(str::to_owned), ..Profile::default() };
        let all = [p("far", Some("#112233")), p("here", Some("#AABBCC"))];
        assert_eq!(of_profile(&all, "Work", Some("here")), Some(0xaa_bbcc));
        assert_eq!(of_profile(&all[..1], "Work", Some("here")), Some(0x11_2233));
        assert_eq!(of_profile(&[p("here", Some("red"))], "Work", None), None);
    }
}
