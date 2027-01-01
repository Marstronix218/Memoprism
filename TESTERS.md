# Try Memoprism (early access)

Thanks for helping test Memoprism. It's a Mac app that keeps track of what you
work on across apps and websites, so you can pick up where you left off, and so
AI agents you approve can know what you're doing without you explaining it again.

This is an early test version. Some things will be rough, and your feedback
decides what gets built next.

## What you need

- A Mac with Apple Silicon (M1 or later) running macOS 26 or later. It won't
  open on Intel Macs or older versions of macOS.
- About 3 GB of free space. After activation Memoprism starts downloading its
  on-device AI model (about 2.5 GB) without asking, so use a connection where
  that's fine.
- About 10 minutes to set it up.

## Install

1. Open the `.dmg` file and drag **Memoprism** into **Applications**.
2. Open Memoprism from Applications, not from the `.dmg` window.
3. If macOS says it can't verify the app, click **Done**. Then open **System
   Settings → Privacy & Security**, scroll down, and click **Open Anyway** next
   to Memoprism. You only do this once for each version. Only do it for a copy
   you got from the person who invited you.

## Activate your invitation

Choose **Continue with Google** to open your browser. Use the Google account
whose email received your beta invitation. Once signed in, copy the Mac
activation code shown on your account page and paste it into Memoprism.
The code can be used once. If it expires, create a new code on the website.

You can also enter your invited email in the app and use the eight-digit
code from your inbox. That code lasts ten minutes.

Your free 14 days start when you activate the Mac app. You can check your
dates at [Your account](https://memoprism.com/account). Reinstalling or
activating another Mac uses the same end date. There is no automatic charge.

Google sign-in uses your browser, Google and Supabase. Activation sends your
email or a one-use code and a random installation ID to Memoprism. Activity
and local AI context stay out of this request. Once the model is downloaded
you can work offline. When access ends, you can export your local database or
delete your data. Keep exported copies private.

## Set it up

1. **Collection.** See what Memoprism records. Window titles and browser history
   are optional, but most facts about you come from them. For window titles, turn on Memoprism under **Privacy & Security
   → Accessibility**. Safari history also needs **Full Disk Access**.
2. **Exclusions.** Password manager apps are already excluded. Exclude password
   manager, banking or health websites with one press each, and add any other
   apps, websites or hours that Memoprism must never record. Do this before you
   continue: it applies from the first minute. If you set Memoprism up with an
   earlier version, nothing is added for you, so look under **Settings →
   Privacy → Exclusions**.
3. **First project.** Optional. Name what you're working on, or skip it.
4. **Local model.** The download is already running. You can carry on while it
   finishes.
5. **Review.** Check which history will be imported and whether app capture will
   start. You can connect an AI app here or later from **AI apps**.

When macOS asks whether Memoprism may control **System Events**, click
**Allow**. That's how it sees which app is in front.

macOS may ask the same about Chrome, Brave, Edge, Chromium, Arc, Vivaldi or Opera.
Click **Allow** so Memoprism can tell when a window is private and skip it. If you don't, it records
time in that browser but no window titles.

**You can close the window.** Memoprism keeps recording in the menu bar at the top
of your screen, and tells you so the first time. Click its icon to pause, open the
window again, or choose **Quit Memoprism** to stop it. ⌘Q quits it too. To have it
start with your Mac, turn on **Settings → Launch at login**.

## What to try

- **Save a project decision.** Open an active project's **Overview**, choose **Add
  decision** and write something you settled, with or without a reason. Check
  that it appears as **Chosen** under **Recent decisions**, then choose
  **Prepare an AI brief** and look for it there. AI apps with project access may
  read it, so use an example if you'd rather not share a real one.
- **Start a project from an email.** Select an example message in Apple Mail.
  Open the project's **About** tab, choose **Import a copy**, then **Read
  selected email in Apple Mail**. You can also paste its text. Try a
  message containing a decision, a deadline and a paragraph you want to leave out. Choose **Review import**, keep one line and press
  **Import privately**. Check the saved text further down **About**. Can you find
  that line again from Overview and turn it into a decision? Only confirm
  the decision if it's OK for AI apps with project access to read it.
- **Try a handoff.** In **About**, choose **Import a copy → Choose file** and
  pick a page exported from Notion or a CSV exported from Google Sheets. This
  copies the file once. It doesn't connect to either service.
  Check that each deadline still belongs to the right task and person.
  Tell us which detail you had to look up in the original.
- **If you imported history**, pick a page you visited in the past week. Can
  you get back to it in under a minute from **Now**? Try search or **Recent
  work**. Click a title to see the visit in **Activity** or **Open** to revisit
  the page. If you skipped import, try finding a window after some work instead.
- **After an hour or two of work:** open **Now**. Is the project it shows the one
  you were on?
- **When you come back to something:** after lunch, a meeting or a weekend, check
  **Now** before you start. Did it help you pick up the thread? What was missing?
- **Ask it something:** on **Now**, try "What have I been working on this week?"
  Answers need the model to have finished downloading.
- **If your AI app can't connect** (ChatGPT, for example): press **Copy my profile**
  under **About you**, check the text and paste it into a chat. Did it help?
- **If you connected an AI app:** ask it about your current project without
  explaining the background, and note what you still had to explain.
- **When it's wrong:** open **About you** and correct it. If you press something by
  mistake, look for **Undo** at the bottom of the window: it stays for about ten
  seconds.
- **Facts about you:** after a few days, **Now** may suggest something like
  "Planning a trip to Tokyo". Answer **Yes**, **Edit** or **No**, and check **Why
  this?** if it surprises you. Tell us about suggestions that were wrong or felt
  too personal. **Settings → Advanced → Feedback report** counts what
  you approved and rejected, and the suggestions Memoprism dropped before you saw
  them. Those numbers stay on your Mac, so include them in your feedback if you're happy to.
- **Decisions:** after some Yes answers, Memoprism asks why you chose it and
  what you decided against. Skip it whenever you like. In **About you** you can also add a
  decision yourself, or say **Changed my mind**. If an AI app you connected
  suggests something you ruled out, or brings up a fact that has nothing to do
  with your question, tell us what you had asked.

A line or two a day about those moments is the most useful feedback you can give.

## What it records

- **Always, while collection is on:** the app in front, and when and for how
  long. In VS Code, Cursor and Cortex Code it also notes which files changed,
  never what's in them.
- **If you allow it:** window titles, and page addresses, titles and searches from
  the browser profiles you choose. Setup imports their last 30 days of history,
  and up to 90 days may be used to build your first profile.
- **Off unless you turn it on in Settings:** Git commits (subject, branch and file
  names of your own commits), and **Screen context**, a prototype that reads the
  text in the window you're using, including the content of pages and documents. It
  skips password fields and anything you excluded, and deletes the raw text
  within 2 hours. The summaries stay for 30 days.
- **Private browsing:** private windows are skipped in Safari, Chrome, Arc, Brave,
  Edge, Firefox, Vivaldi, Opera and Chromium. In Zen and Orion, Memoprism can't tell
  which windows are private, so it records the time but no window titles. Firefox
  private windows are recognized in English and Japanese only.
- **Never:** screenshots, audio, keystrokes or your clipboard.

Titles and web addresses can contain private details, so use exclusions for
anything sensitive. If this is a work Mac, check that your employer allows it.

## Where it goes

- Your activity and the AI model stay on your Mac. Detailed activity is normally
  deleted after 30 days.
- An AI app never sees a suggested fact about you. If you let it read your
  profile, it gets only the ones you said **Yes** to, your decisions and notes you
  wrote, and only those that fit what it asks about. It can still see activity or
  projects if you allowed those.
- An AI app sees only what you approve, but it may send that to its own cloud
  service. You can revoke access in **AI apps**. That stops new reads and can't
  recall what the app already has.
- About once a day Memoprism asks memoprism.com whether there is a new version. The
  request holds nothing about you, but like any website, memoprism.com sees your
  IP address. You can turn this off.
- Nothing else is reported back automatically. Crash and usage counts are off unless
  you turn them on, and stay on your Mac until you choose to email them. Usage
  counts say on how many days you used Memoprism and opened past work from it, and
  how often you searched and asked. They never include what you searched for,
  asked or opened.

The [privacy model](docs/privacy-model.md) has the full detail.

## Send feedback

Click **Feedback** in the sidebar. It opens [memoprism.com/feedback](https://memoprism.com/feedback)
in your browser, where you can report a bug, suggest an idea or vote for one.
No account is needed, and the app sends nothing along. Bug reports stay private.
Ideas can become public.

After a week, tell us how long it took to find your first item and whether you
came back on another day to find something without a reminder. What would you
have used instead? You can leave out page titles, names and URLs.

## Updates

When a new version is out, Memoprism shows a small **Update ready** notice.
Choose **Update and restart** to install it, or **Later** to carry on. Nothing is
installed until you choose, and your data stays. If you can't change files in
Applications yourself, macOS asks for an administrator's password.

Memoprism looks for a new version shortly after it opens and about once a day. To
look right away, or to turn this off, go to **Settings → Advanced → Updates**.
Before you sign in, and after your beta access has ended, both are on the sign-in
screen instead.

**Window titles may stop after an update.** Until Memoprism is signed with an
Apple Developer ID, macOS treats each version as a new app. If titles are missing,
turn Memoprism off and on again under **System Settings → Privacy & Security →
Accessibility**.

Version 0.1.1 and earlier can't update themselves. To move on from those, or if an
update doesn't work, quit Memoprism, drag the new version into Applications and
choose **Replace**. macOS may ask you to approve the app again.

## Uninstall

1. In **Settings**, turn off **Launch at login**, then click **Delete
   everything**.
2. Choose **Quit Memoprism** from the menu bar icon, then drag Memoprism from Applications
   to the Trash.
3. In Finder, choose **Go → Go to Folder**, enter
   `~/Library/Application Support/`, and move the `com.memoprism.desktop` folder
   to the Trash. It holds the AI model and any backups.
4. If you connected an agent, remove the `memoprism` entry from its settings.
