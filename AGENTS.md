# GetNotic

GetNotic is a private work-memory app for macOS, with a Windows and Linux app (`getnotic-rs/`, Rust + GPUI) in alpha. Meetings are one input. Preserve local processing defaults, capture exclusions, retention behavior, and separate consent boundaries for meeting-library access, screen memory, remote inference origins, and Agent Mode actions. [PRIVACY.md](PRIVACY.md) defines the data and network contract.

## Working agreements

- Complete the requested scope through relevant verification and correction of failures caused by the change. Reuse authorization already given; ask when a material decision or action exceeds that scope. Keep reviews and audits read-only unless implementation is requested.
- Open pull requests as drafts while still pushing fixes, and mark them ready for review when complete.
- Preserve unrelated work. When committing is authorized, stage only task files. Publication, releases, and production changes require authorization covering those actions.
- Run checks relevant to the change and required by the repository. Repeat or broaden them when new changes, failures, or unresolved risks justify it. Documentation-only edits need link and diff checks, not an app build.
- Local compilation and non-UI tests are allowed. Verify the tested revision includes the requested changes.
- When a change alters what an existing test expects, list it under the pull request template's **Changed test expectations** with the reason.
- When fixing a bug that reached users, add the check that would have caught it — a capture replay trace, a model scenario, a day-in-the-life assertion, or an upgrade check — and confirm it fails with the fix undone.
- `getnotic-rs/` owns the cross-platform application. The macOS Swift bridge lives in `getnotic-rs/macos-bridge`; preserve its Swift package pins unless the task calls for an update or a verified incompatibility blocks it.

## References by task

Read the relevant sections when the task touches them:

- Build, CLI packaging, runtime, or tests: [getnotic-rs/README.md](getnotic-rs/README.md).
- Capture, retention, or data leaving the computer: [PRIVACY.md](PRIVACY.md).
- The Windows and Linux app: [getnotic-rs/README.md](getnotic-rs/README.md).
- Signing, release artifacts, or publication: the relevant workflow and `getnotic-rs/` packaging scripts.
- Website changes: [web/CLAUDE.md](web/CLAUDE.md).
- Video work: [Video/AGENTS.md](Video/AGENTS.md) and the selected project's guide.
- Retrieving recorded work through the CLI or MCP: [.agents/skills/getnotic-cli/SKILL.md](.agents/skills/getnotic-cli/SKILL.md).

Report whether the requested result was built, tested, installed, or released, with any concrete blocker and remaining work. A successful build or CI run alone does not establish installation or release completion.
