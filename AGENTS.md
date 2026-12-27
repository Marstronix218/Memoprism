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

## Check changes in the app

After you change `apps/desktop`, run the click-through test on a Mac before you
say the change works:

```sh
npm run test:app
```

1. Look at every picture in `apps/desktop/e2e/results`, not only at pass or
   fail. The test checks words and buttons; you check that the screens look
   right.
2. Fix what fails or looks wrong, then run it again. Use `-- --no-build` only
   when nothing but the test itself changed since the last build.
3. When you change a screen or its wording on purpose, update
   `apps/desktop/e2e/first-days.e2e.ts` to match. Never skip or loosen a check
   to make it pass.

Not on a Mac? Say that you didn't run it. "App test" on GitHub runs it on every
pull request.

A script answers in place of the on-device model, so a pass says nothing about
how good real answers are. More in [docs/testing.md](docs/testing.md#click-through-test).
