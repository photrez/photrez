# Photrez Translation Guide

Photrez has one catalog file per locale under `crates/photrez/locales`. The file name is the locale code. The files are embedded at compile time through [rust-i18n](https://github.com/longbridge/rust-i18n). The Settings list discovers these catalogs automatically.

## Catalog shape

One file per locale. The file name is the locale code. The keys are flat and dotted. A key is the same string that the code asks for:

```yaml
"adjustments.basic": "Basic"
"dialogs.about.tagline": "Native desktop image studio. Lean. Offline. Under 80 MB."
```

## Edit a translation

1. Edit the value in the locale file. Keep the key unchanged.
2. Keep the placeholders such as `%{count}` unchanged. Do not translate a placeholder name.
3. Keep every value non-empty.
4. Run `cargo test -p photrez i18n::tests --lib` and include the change in a pull request.

## Add or change a key

1. Add the key to `crates/photrez/locales/en.yml` with the English text.
2. Add the same key with a translated value to every other locale file. The key-set and empty-value tests reject a missing or empty translation.
3. Run `cargo test -p photrez --lib i18n::tests`.

## Add a language

1. Copy an existing catalog to `crates/photrez/locales/<code>.yml`. Use the locale code as the file name.
2. Add the locale code to `available-locales` in `crates/photrez/Cargo.toml`. This list is metadata; the Settings list discovers locales from the embedded catalogs.
3. Translate `locale.name` and every other value. No Rust locale registration is needed.
4. Run `cargo test -p photrez --lib i18n::tests`.

The Settings list reads embedded app catalogs through
`rust_i18n::available_locales!()`. Photrez currently ships 15 locales: `en`,
`id`, 7 international locales (`de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `zh-CN`),
and 6 Indonesian regional locales (`ban`, `bjn`, `jv`, `min`, `nij`, `su`). It
uses each catalog's `locale.name`, keeps English first, Bahasa Indonesia second,
international locales alphabetically next, and Indonesian regional locales
alphabetically last. The list scrolls automatically once it exceeds the panel
max height. The Cargo metadata list configures extraction only; it does not
drive runtime discovery.

The chosen locale is stored under `photrez.locale`. Exact and prefix matches
resolve first (`zh-CN`, `pt-BR`); when a single shipped catalog owns a primary
language subtag, tags like `zh`, `zh-Hans`, `zh-SG` resolve to `zh-CN` and
`pt`, `pt-PT` resolve to `pt-BR`. Unknown locale tags fall back to English.

## Font fallback and CJK support

Photrez embeds `inter-latin.ttf` only (0 MB CJK font overhead). Non-Latin
glyphs resolve through OS native per-glyph fallback. On the workspace root,
`zh`, `ja`, and `ko` locales apply a per-locale fallback chain so Han
Unification glyphs match the active language:

- `zh-CN`: `Microsoft YaHei UI`, `PingFang SC`, `Noto Sans CJK SC`
- `ja`: `Yu Gothic UI`, `Hiragino Sans`, `Noto Sans CJK JP`
- `ko`: `Malgun Gothic`, `Apple SD Gothic Neo`, `Noto Sans CJK KR`

On minimal Linux distributions or portable tarball installs, install
`fonts-noto-cjk` (or the distro equivalent) for complete CJK glyph coverage.

## Runtime lookups

Call sites use `rust_i18n::t!` after `use rust_i18n::t;`. The macro resolves a
key in the active locale, then in English. A key that no locale carries renders
as the key itself. GPUI takes owned `String` values, so call sites wrap the
macro's `Cow<str>` result in `String::from(...)`.

`crate::i18n::t_args` and `crate::i18n::t_plural` stay as helpers. The `t!` macro
needs its arguments at compile time, and rust-i18n has no plural support.
Plural lookups choose `{base}_one` only when the count is `1` and `{base}_other`
otherwise. They do not implement locale-specific plural categories.

## Toolkit strings

`gpui-kit` ships its own strings under the `gpui_component` namespace. The app catalog can override them:

```yaml
"gpui_component.Calendar.month.February": "Februari"
```

The key name must match the toolkit catalog exactly. Copy it from the toolkit source at `crates/component/locales/ui.yml`.

The app uses the toolkit's button, icon, scroll, sizing and theme pieces. None of them reads a toolkit string in production code, so the app shows no toolkit string today and no override exists yet. The merge is wired before the toolkit init, so a later override is data only.

## Gates

- `cargo test -p photrez --lib i18n::tests` checks all 15 discovered locales for
  missing keys, empty values, placeholder mismatches, missing locale names, and
  checks all 12 Latin locales (`en`, `id`, `de`, `es`, `fr`, `pt-BR`, `ban`,
  `bjn`, `jv`, `min`, `nij`, `su`) for glyph coverage against `inter-latin.ttf`
  plus reviewed fallbacks. Release-reference comparisons apply to `en`.
- CI runs `cargo test -p photrez i18n::tests::every_literal_lookup_resolves --lib`. That gate checks that every literal key passed to `t_args` or `t_plural` exists in every locale.

## Translation rules

- Translate values, not keys or product names.
- Keep punctuation, line breaks, and formatting markers where they carry meaning.
- Keep placeholders and their spelling unchanged.
- Review the strings in the native application at the final display size, especially the longer Indonesian text.

## Indonesian and regional catalogs (register and glossary)

For Bahasa Indonesia (`id`) and all six Indonesian regional catalogs (`ban`,
`bjn`, `jv`, `min`, `nij`, `su`), use a polite-neutral everyday register (warm
and respectful in dialogs, concise in buttons, option bars, and menus) and the
three-tier terminology rule:

1. **UI actions, navigation, and dialogs:** translate fully into Indonesian or
   the regional language (Save, Open, Close, Cancel, Reset, Delete, Settings,
   prompts).
2. **Common visual terms:** translate when a natural word exists (Color, Width,
   Height, Rotate, Flip, Brush, Eraser, Text, Shadow, Bright, Dark).
3. **Specific editor and technical terms:** keep English or standard loanwords
   (`Layer`, `Canvas`, `Crop`, `Fill`, `Stroke`, `Opacity`, `Blend Mode`,
   `Gradient`, `Snap`, `Export`, `Zoom`, `Saturation`, `Flow`, `Smoothing`,
   `Preset`, `Cache`, `Autosave`, `Rasterize`, `Tone Curve`, `Color Grading`,
   `Feather`, `Font`, `Hue`, `Luminance`, `DPI`/`PPI`, `RGB`, `HSL`, `GPU`,
   `WebP`, `PNG`, `JPEG`, `Unsharp masking`). Keep international locales (`de`,
   `es`, `fr`, `ja`, `ko`, `pt-BR`, `zh-CN`) on standard localized graphics
   editor terminology.
