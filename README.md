# Evidence: atmosphere (ADR 0048)

Images written by `crates/platform-pc/tests/atmosphere.rs` (`target/evidence/atmosphere/`) and composed side by side (before = the same scene with `set_atmosphere(None)`).

- `sheet-clear_day.png`: `Atmosphere::DEFAULT`, the far ground and ridges fade into a pale haze.
- `sheet-valley_mist.png`: `VALLEY_MIST`, dense at the base, gone 60 m above it.
- `sheet-valley.png`: the height falloff (low ground misty, high ground clear).
- `sheet-sun_behind.png`, `sheet-halo.png`: the sun's lobe (Mie) warms the fog toward the sun and halos the sky.
- `sheet-dusk-shafts.png`: `DUSK`, without and with sun shafts behind the posts.
- `shafts_0deg.png`, `shafts_30deg.png`, `shafts_quarter_720p.png`: the shafts turning with the sun and at a quarter-resolution pass.
- `sheet-paths.png`: GPU and CPU T&L paths, same air.
- `sheet-modes.png`: with MSAA, the post stack and half internal scale.
- `cost-radeon-renoir.md`: GPU time per pass at 1080p on an integrated Radeon (`the_air_costs_little_on_the_gpu`, ignored by default).
