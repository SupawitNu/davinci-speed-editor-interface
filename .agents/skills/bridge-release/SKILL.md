---
name: bridge-release
description: Build and verify Speed Editor Bridge Windows bundles and prepare GitHub Release assets. Use for packaging or distribution work.
---

1. Run `node scripts/project.mjs map` to locate release and verification entry points.
2. Run `node scripts/project.mjs verify` before packaging.
3. Build the package with `pwsh -File scripts/package-windows.ps1`. Inspect the resulting entries and verify the checksum in `target/dist`.
4. For distribution conditions and the virtual input smoke test, read [the release notes](references/windows-release.md).
