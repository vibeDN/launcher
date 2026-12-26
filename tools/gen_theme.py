#!/usr/bin/env python3
"""Генерирует ui/theme.slint из палитры matugen (MD3, тёмная и светлая схемы).

Запуск из корня репозитория: python3 tools/gen_theme.py [#HEX]
Seed по умолчанию — акцент лаунчера #5EC64D. Hex в UI нигде больше не пишется.
"""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SEED = sys.argv[1] if len(sys.argv) > 1 else "#5EC64D"

# Роли matugen (snake_case) -> свойства Theme (kebab-case).
ROLES = [
    "primary", "on_primary", "primary_container", "on_primary_container",
    "secondary_container", "on_secondary_container",
    "tertiary", "tertiary_container", "on_tertiary_container",
    "error", "error_container", "on_error_container",
    "surface", "surface_container_lowest", "surface_container_low",
    "surface_container", "surface_container_high", "surface_container_highest",
    "on_surface", "on_surface_variant", "outline", "outline_variant",
    "inverse_surface", "inverse_on_surface", "scrim",
]

out = subprocess.run(
    ["matugen", "color", "hex", SEED, "-j", "hex", "--dry-run"],
    check=True, capture_output=True, text=True,
).stdout
colors = json.loads(out)["colors"]

lines = [
    "// Сгенерировано tools/gen_theme.py из matugen. Не править руками.",
    f"// seed: {SEED}, тип схемы: tonal-spot (по умолчанию matugen).",
    "export global Theme {",
    "    in-out property <bool> dark: true;",
    "",
]
for role in ROLES:
    kebab = role.replace("_", "-")
    dark = colors[role]["dark"]["color"].upper()
    light = colors[role]["light"]["color"].upper()
    # Пара «тёмная / светлая» меняется из Rust (смена акцента), итоговая роль выбирает по флагу dark.
    lines.append(f"    in-out property <color> {kebab}-d: {dark};")
    lines.append(f"    in-out property <color> {kebab}-l: {light};")
    lines.append(f"    out property <color> {kebab}: dark ? {kebab}-d : {kebab}-l;")

lines += [
    "",
    "    // Шкала форм MD3 (эталон, раздел 3). Промежуточных значений вроде 24 нет.",
    "    out property <length> shape-xs: 4px;",
    "    out property <length> shape-sm: 8px;",
    "    out property <length> shape-md: 12px;",
    "    out property <length> shape-lg: 16px;",
    "    out property <length> shape-lg-inc: 20px;",
    "    out property <length> shape-xl: 28px;",
    "    out property <length> shape-xl-inc: 32px;",
    "    out property <length> shape-xxl: 48px;",
    "    out property <length> shape-full: 999px;",
    "",
    "    // State layers (эталон, раздел 5).",
    "    out property <float> state-hover: 0.08;",
    "    out property <float> state-focus: 0.10;",
    "    out property <float> state-press: 0.10;",
    "    out property <float> state-drag: 0.16;",
    "}",
    "",
]

# Rust-сторона: применение палитры (src/theme.rs считает пары для нового seed).
apply = [
    "// Сгенерировано tools/gen_theme.py. Не править руками.",
    "use crate::{App, Theme};",
    "use slint::{Color, ComponentHandle};",
    "",
    "fn color(hex: &str) -> Color {",
    "    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);",
    "    Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)",
    "}",
    "",
    "/// Sets the dark and light color of one role; unknown names are ignored.",
    "pub fn set_role(app: &App, role: &str, dark: &str, light: &str) {",
    "    let t = app.global::<Theme>();",
    "    match role {",
]
for role in ROLES:
    kebab = role.replace("_", "-")
    snake = role
    apply.append(f'        "{kebab}" => {{ t.set_{snake}_d(color(dark)); t.set_{snake}_l(color(light)); }}')
apply += ["        _ => {}", "    }", "}", ""]
(ROOT / "src" / "theme_apply.rs").write_text("\n".join(apply), encoding="utf-8")

target = ROOT / "ui" / "theme.slint"
target.write_text("\n".join(lines), encoding="utf-8")
print(f"записано {target} ({len(ROLES)} ролей)")
