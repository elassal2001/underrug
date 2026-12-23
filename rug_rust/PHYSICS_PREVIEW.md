# Motion V3 preview

Build the desktop preview from this directory on Windows x64 with the Rust toolchain and Windows SDK.

```powershell
cargo build --release --locked --features physics-preview --bin under_the_rug_rs
cargo test --release --locked --features physics-preview --bin under_the_rug_rs xpbd
cargo test --release --locked --features physics-preview --bin under_the_rug_rs motion_tests
```

The branch changes Realistic Cloth. The optional `physics-preview` feature identifies the preview in Settings and uses `%APPDATA%\UnderTheRug\settings-motion-v3.cfg` for display preferences. Classic mode is unchanged. Desktop icons, wallpaper, startup registration, and account/trial state are shared with the regular application.

## Compare against Physics V2 (813457b)

Exit each version from the tray before launching the other. Match the rug, size, rotation, dust setting and Realistic mode (واقعي). Show the rug and use test icons. Leave startup and wallpaper settings alone during the comparison.

1. Drag the top-right corner diagonally toward the center in half a second. Release, pause, pick up the folded lip and unfold it. Watch for sliding at the opposite edge and drift after settling.
2. Double-click to flatten. Push a side inward and release. Repeat with the opposite corner and at 155% scale. Look for a rolling crest without a sharp spike or layer penetration.
3. Slide the middle slowly and then quickly. Change direction and release. Repeat while crossing the overlay boundary. Check that the cloth stays under the pointer.
4. Drag a test icon out of an exposed area. Verify the icon is accessible and the bump settles after refresh.

For timing comparisons, capture the same gesture on the same Windows machine at the same refresh rate and compare frame intervals and input delay. Headless physics timings exclude GPU work and desktop presentation.

## What to look for in V3

On a flat rug the center now uses a spring-driven carry. Grip slightly above center, move horizontally, then reverse. The gripped point tracks the pointer while the border lags, the front rolls up, and the corners settle when released. A real fold, an edge grab, or a stacked rug still uses the full contact solver. Test the smallest scale too. Both the geometry and projected shadows should remain visible without leaving stale pixels as the overlay moves.
