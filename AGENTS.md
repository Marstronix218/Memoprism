# Memoprism product direction

Keep Memoprism usable as a standalone Mac app. For browser recall, prioritize
foreground app and window tracking, opt-in screen context, and selected-profile
browser history import. Verify the core experience with no extension installed.

The browser companion in `apps/extension` is a **parked experiment**. Keep its
code and compatibility tests. Do not add features, promote pairing in onboarding,
or make it a release requirement. Preserve privacy safeguards when changing
shared collection code.

Revisit the companion only when real users report a meaningful recall gap that
desktop collection cannot resolve. See [PRD §4.6](memoprism_prd.md#46-optional-post-mvp-chrome-extension).
