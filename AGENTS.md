# Speed Editor Bridge

- Run `node scripts/project.mjs map` before looking for entry points. Windows GPUI is the desktop target. Keep the CLI and the application-specific routes compatible with their existing profiles.
- Before non-trivial changes, write four lines covering Target, Entry/Hook, Constraints and Verification. Use fast effort for familiar scoped work and high effort for architecture, unfamiliar integration and repeated failures.
- Run `node scripts/project.mjs verify` after edits. Retry a failed validation once after investigating. Report the exact command and error if it still fails. Capture lessons from subtle failures in the closest project rule and add a focused deterministic check.
- Use the [Windows release workflow](.agents/skills/bridge-release/SKILL.md) for packages. Build outputs and hook state live under `target/`. Keep machine profiles and credentials outside releases. Review destination and visibility before publishing.
- Keep lifecycle logic in `scripts/project.mjs`. The shared definitions in `.agents/hooks.json` are mirrored by the Codex and Claude adapters. The OpenCode plugin calls the same validator.
- Get explicit approval for paid creative tool calls after showing the estimate. Preserve asset provenance for any generated assets used in releases.
