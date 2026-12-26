// Сгенерировано tools/gen_theme.py. Не править руками.
use crate::{App, Theme};
use slint::{Color, ComponentHandle};

fn color(hex: &str) -> Color {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Sets the dark and light color of one role; unknown names are ignored.
pub fn set_role(app: &App, role: &str, dark: &str, light: &str) {
    let t = app.global::<Theme>();
    match role {
        "primary" => { t.set_primary_d(color(dark)); t.set_primary_l(color(light)); }
        "on-primary" => { t.set_on_primary_d(color(dark)); t.set_on_primary_l(color(light)); }
        "primary-container" => { t.set_primary_container_d(color(dark)); t.set_primary_container_l(color(light)); }
        "on-primary-container" => { t.set_on_primary_container_d(color(dark)); t.set_on_primary_container_l(color(light)); }
        "secondary-container" => { t.set_secondary_container_d(color(dark)); t.set_secondary_container_l(color(light)); }
        "on-secondary-container" => { t.set_on_secondary_container_d(color(dark)); t.set_on_secondary_container_l(color(light)); }
        "tertiary" => { t.set_tertiary_d(color(dark)); t.set_tertiary_l(color(light)); }
        "tertiary-container" => { t.set_tertiary_container_d(color(dark)); t.set_tertiary_container_l(color(light)); }
        "on-tertiary-container" => { t.set_on_tertiary_container_d(color(dark)); t.set_on_tertiary_container_l(color(light)); }
        "error" => { t.set_error_d(color(dark)); t.set_error_l(color(light)); }
        "error-container" => { t.set_error_container_d(color(dark)); t.set_error_container_l(color(light)); }
        "on-error-container" => { t.set_on_error_container_d(color(dark)); t.set_on_error_container_l(color(light)); }
        "surface" => { t.set_surface_d(color(dark)); t.set_surface_l(color(light)); }
        "surface-container-lowest" => { t.set_surface_container_lowest_d(color(dark)); t.set_surface_container_lowest_l(color(light)); }
        "surface-container-low" => { t.set_surface_container_low_d(color(dark)); t.set_surface_container_low_l(color(light)); }
        "surface-container" => { t.set_surface_container_d(color(dark)); t.set_surface_container_l(color(light)); }
        "surface-container-high" => { t.set_surface_container_high_d(color(dark)); t.set_surface_container_high_l(color(light)); }
        "surface-container-highest" => { t.set_surface_container_highest_d(color(dark)); t.set_surface_container_highest_l(color(light)); }
        "on-surface" => { t.set_on_surface_d(color(dark)); t.set_on_surface_l(color(light)); }
        "on-surface-variant" => { t.set_on_surface_variant_d(color(dark)); t.set_on_surface_variant_l(color(light)); }
        "outline" => { t.set_outline_d(color(dark)); t.set_outline_l(color(light)); }
        "outline-variant" => { t.set_outline_variant_d(color(dark)); t.set_outline_variant_l(color(light)); }
        "inverse-surface" => { t.set_inverse_surface_d(color(dark)); t.set_inverse_surface_l(color(light)); }
        "inverse-on-surface" => { t.set_inverse_on_surface_d(color(dark)); t.set_inverse_on_surface_l(color(light)); }
        "scrim" => { t.set_scrim_d(color(dark)); t.set_scrim_l(color(light)); }
        _ => {}
    }
}
