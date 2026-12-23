## Summary

<!-- Describe what this PR does and why -->

## Type of Change

- [ ] `feat`: New feature (minor SemVer)
- [ ] `fix`: Bug fix (patch SemVer)
- [ ] `refactor`: Code restructuring without behavior change
- [ ] `perf`: Performance or memory improvement
- [ ] `docs`: Documentation only
- [ ] `ci` / `chore`: Tooling, workflows, or maintenance

## Checklist

- [ ] PR title follows **Conventional Commits** (e.g. `feat(postgres): add TLS support`).
- [ ] Respects Clean/Hexagonal boundaries defined in `AGENTS.md` (no UI/driver coupling, no blocking I/O on UI thread).
- [ ] `cargo fmt --all -- --check` passes.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes.
- [ ] `cargo test --workspace` passes with new tests covering added behavior.
