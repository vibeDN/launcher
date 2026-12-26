// Runtime Material 3 palette from one seed color (tonal spot, like matugen's default). The UI roles live in
// ui/theme.slint as light/dark pairs; this module computes the pairs for a new seed.
use material_colors::{color::Argb, theme::ThemeBuilder};

/// (role in kebab-case, dark #RRGGBB, light #RRGGBB) for every role the Slint Theme has.
pub fn palette(seed: &str) -> Option<Vec<(&'static str, String, String)>> {
    let seed = u32::from_str_radix(seed.trim_start_matches('#'), 16).ok().filter(|_| seed.trim_start_matches('#').len() == 6)?;
    let theme = ThemeBuilder::with_source(Argb::from_u32(0xff00_0000 | seed)).build();
    let (d, l) = (&theme.schemes.dark, &theme.schemes.light);
    let hex = |c: Argb| format!("#{:02X}{:02X}{:02X}", c.red, c.green, c.blue);
    macro_rules! roles {
        ($($name:literal => $field:ident),* $(,)?) => { vec![$(($name, hex(d.$field), hex(l.$field))),*] };
    }
    Some(roles![
        "primary" => primary, "on-primary" => on_primary, "primary-container" => primary_container,
        "on-primary-container" => on_primary_container, "secondary-container" => secondary_container,
        "on-secondary-container" => on_secondary_container, "tertiary" => tertiary,
        "tertiary-container" => tertiary_container, "on-tertiary-container" => on_tertiary_container,
        "error" => error, "error-container" => error_container, "on-error-container" => on_error_container,
        "surface" => surface, "surface-container-lowest" => surface_container_lowest,
        "surface-container-low" => surface_container_low, "surface-container" => surface_container,
        "surface-container-high" => surface_container_high, "surface-container-highest" => surface_container_highest,
        "on-surface" => on_surface, "on-surface-variant" => on_surface_variant, "outline" => outline,
        "outline-variant" => outline_variant, "inverse-surface" => inverse_surface,
        "inverse-on-surface" => inverse_on_surface, "scrim" => scrim,
    ])
}

#[cfg(test)]
mod tests {
    use super::palette;

    // The same seed matugen turned into ui/theme.slint: the two generators must agree.
    #[test]
    fn matches_the_matugen_palette() {
        let p = palette("5EC64D").unwrap();
        let get = |role: &str| p.iter().find(|r| r.0 == role).map(|r| (r.1.clone(), r.2.clone())).unwrap();
        assert_eq!(get("primary"), ("#A5D396".into(), "#406836".into()));
        assert_eq!(get("surface"), ("#11140F".into(), "#F8FBF1".into()));
        assert_eq!(get("on-surface"), ("#E1E4DA".into(), "#191D17".into()));
    }

    #[test]
    fn bad_seeds_are_rejected() {
        assert!(palette("xyz").is_none() && palette("12345").is_none() && palette("").is_none());
    }
}
