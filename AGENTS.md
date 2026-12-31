# Memoprism

## Product direction

Keep Memoprism usable as a standalone Mac app. For browser recall, prioritize
foreground app and window tracking, opt-in screen context, and selected-profile
browser history import. Verify the core experience with no extension installed.

The browser companion in `apps/extension` is a **parked experiment**. Keep its
code and compatibility tests. Do not add features, promote pairing in onboarding,
or make it a release requirement. Preserve privacy safeguards when changing
shared collection code.

Revisit the companion only when real users report a meaningful recall gap that
desktop collection cannot resolve. See [PRD §4.6](memoprism_prd.md#46-optional-post-mvp-chrome-extension).

## Record project decisions and next steps

At the end of a task, use Memoprism's `report_project_update` MCP tool for the
`Memoprism` project when the user explicitly made or approved a new project
decision or agreed to a concrete unfinished next step. Put decisions in
`decisions` and unfinished next steps in `open_items`. Keep entries short and
omit secrets and personal details. Skip the report when there is nothing new.
If the tool is unavailable or needs approval, mention that in the handoff.

## Check changes in the app

While you work on `apps/desktop`, run only the tests that open no windows:

```sh
npm run test:rust
npm test
```

The click-through test opens and closes the app several times and interrupts
whoever is using the Mac. Run it only when you changed screens, wording, setup,
or how the app starts, closes or reopens. Run it once, at the end, and ask
first:

```sh
npm run test:app
```

For any other change, leave it to "App test" on GitHub, which runs on every pull
request and every push to `main`. Say that you didn't run it locally. Suggest a
pull request for risky changes, so the test runs before they reach `main`.

When you do run it:

1. Look at every picture in `apps/desktop/e2e/results`, not only at pass or
   fail. The test checks words and buttons; you check that the screens look
   right.
2. Fix everything that fails or looks wrong, then ask before you run it again. Use `-- --no-build` only
   when nothing but the test itself changed since the last build.
3. When you change a screen or its wording on purpose, update
   `apps/desktop/e2e/first-days.e2e.ts` to match. Never skip or loosen a check
   to make it pass.

A script answers in place of the on-device model, so a pass says nothing about
how good real answers are. More in [docs/testing.md](docs/testing.md#click-through-test).
