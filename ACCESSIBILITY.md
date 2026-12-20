# Accessibility: WCAG 2.1, levels A and AA

The site and the Care Operations Platform meet WCAG 2.1 AA **in their own code, on every page**. No widget, overlay or accessibility button is used, and no text on the site says that one makes it accessible. If one is ever added, it is one more help for the visitors who want it: it never replaces this work.

An automatic tool finds only part of the problems. The results below are what was tested and how. They are not a certification, and [what still has to be tried by hand](#still-to-be-done-by-hand) is listed at the end.

## How to test

```bash
bash scripts/build.sh                               # builds target/release/meridian_medical
cd scripts/check-a11y && npm install && cd ../..    # once: axe-core and playwright-core, dev only
node scripts/check-a11y/check.mjs                   # every page, about 1 minute
node scripts/check-a11y/check.mjs --page /platform/claims   # only one page
```

It needs Node and Chrome or Edge installed (it downloads no browser). If nothing answers at `http://127.0.0.1:3018` it starts the release server and stops it at the end (`--base <url>` checks another address). It reads the routes from `src/app.rs`, so a new page is checked without changing the script, and it adds one address that does not exist, for the 404 page. It blocks every request to another site, so nothing leaves the computer. Each page is checked on a desktop (1280 x 800) and a phone (390 x 844), and the check stops with an error when:

| What it checks | WCAG |
|---|---|
| axe-core finds an error of level A or AA (2.0 or 2.1) | All the criteria a tool can decide |
| The page scrolls sideways at 320 px wide (the same as a 1280 px window at 400 % zoom) | 1.4.10 Reflow |
| Something reacts to the mouse (a row, a card) and there is no link or button for the keyboard | 2.1.1 |
| The site's phone menu or the platform's phone navigation does not open with Enter, close with Escape or give the focus back; the navigation does not take the focus | 2.1.1, 2.1.2, 2.4.3 |
| The platform's lock screen does not take the focus, or Tab leaves it | 2.4.3 |
| "Skip to content" is not the first stop of Tab, or does not move the focus to the content | 2.4.1 |
| The 3D spine has no text alternative or no pause button, or does not start paused with "reduce motion" | 1.1.1, 2.2.2 |

It also fails when a page asks for something from another site or a script of the page stops with an error. axe's "best practice" rules are listed without failing.

The checker lives in `scripts/check-a11y/` with its own `package.json`. It is not part of the Rust build, and `scripts/` is in `.vercelignore`, so the deploy never sees it.

**Run it before merging any visible change.**

## Results: December 20, 2026

22 pages (the 21 routes of `src/app.rs` and the 404 page), desktop and phone, axe-core 4.14.1, Chrome.

| | Before | After |
|---|---|---|
| Pages with a WCAG A or AA error found by the check | 21 of 22 | **0** |
| Text below the minimum contrast, 1.4.3 | 21 pages (814 elements, desktop and phone) | 0 |
| Fields with no name (the text boxes of 6 tools and the 10 fields of the patient matcher), 1.3.1 and 4.1.2 | 6 pages | 0 |
| Progress bars with no name, 4.1.2 | 2 pages | 0 |
| Boxes that scroll but cannot be reached with the keyboard (tables, code), 2.1.1 | 6 pages | 0 |
| Pages that scroll sideways at 320 px, 1.4.10 | 8 pages | 0 |
| Rows and cards that react only to the mouse (Claim Scrubber, Automations), 2.1.1 | 2 pages | 0 |
| Lock screen: the focus stayed on the page behind it, 2.4.3 | 1 | 0 |
| Heading levels that skip one (best practice) | 18 pages | 0 |
| Page without a `main` landmark (the 404 page, best practice) | 1 page | 0 |

The menus were also checked by reading the code before the change: neither the site's phone menu nor the platform's phone navigation closed with Escape, and the navigation did not take the focus when it opened.

### What was fixed

- **Colours:** five colour tokens of `style/input.css` are a little darker, so every text that uses them passes 4.5:1 on its lightest background: `faint` (#8a95a0 → #636b73), `gold` (#b07a1f → #835b17), `sage` and `good` (#2e8a62 → #287855), `danger` (#b4483c → #b0463b) and `warn` (#b87314 → #995f11). The labels of the platform's sidebar and of the home page's dark section went from 35 % and 45 % white to 60 %. The step numbers of "How we treat" are a darker blue (3.4:1, large text).
- **Names:** every text box has a name (`aria-label` with the title of its card), and so does each field of the patient matcher ("First name, EMR (eClinicalWorks)"). Progress bars say what they measure.
- **Keyboard:** a table, a list or a code box that scrolls can be reached with Tab and moved with the arrow keys; the tables and lists are named after their card. A row of the Claim Scrubber and a card of Automations now have a button (the patient, the recipe) that does the same as clicking them.
- **Menus and dialogs:** Escape closes the site's phone menu and the platform's navigation and gives the focus back to their button. The navigation and the lock screen are dialogs that take the focus when they open and keep Tab inside them (`trap_tab` in `src/components/browser.rs`).
- **"Skip to content"** is the first stop of Tab on the website and in the platform.
- **Focus:** always visible, also on the text boxes that hid it (`outline-none`): a 2 px ring, gold on the dark sidebar.
- **Reflow at 320 px:** a grid cell may now shrink below its widest line, so long code and tables scroll inside their own box and long words wrap. Text that was cut with "…" now wraps.
- **Charts:** each chart has its numbers in a table that screen readers read (the tooltips need a mouse), Escape closes a tooltip, and the "Target" label is drawn over the data line, with a white halo, instead of under it.
- **The 3D spine:** a "Pause rotation" button (it says "Play rotation" when stopped). With "reduce motion" it starts paused. The pulsing status dots stop after two pulses (under 5 seconds).
- **Headings:** the title of each card is an `h2`, so no level is skipped.

### Looked at by hand

| What | Result |
|---|---|
| **Contrast that axe could not decide** (text over gradients, pictures and translucent layers: 87 elements on 13 pages, desktop and phone), measured on the pixels behind each text | 81 of 87 at the minimum or more on every pixel. The other six readings were checked on a zoomed screenshot. Four are the method, not the page: the measuring box catches the line above the hero title and the underline of a highlighted phrase, and it cannot hide the text of an SVG chart. The real one was the "Target" label of the Command Center's chart, which sat under the data line (twice: desktop and phone). It is now drawn on top of the line, with a white halo, clear of the last point |
| **Focus**, 2.4.7, Tab through 12 pages of every type, desktop and phone | Every stop shows a ring. The only exception is the calendar button inside the date field of the portal, which Chrome draws itself |
| **Focus order**, 2.4.3 | Skip link, header, navigation, then the content, in reading order |
| **Zoom at 200 %** (a 640 x 400 window), 1.4.4 | No sideways scrolling, nothing cut, on the same 12 pages and the 404 page |
| **Text spacing**, 1.4.12 (line height 1.5, letters 0.12 em, words 0.16 em, paragraphs 2 em) | No sideways scrolling. Some labels of the charts, the schedule and the document list were cut with "…": they now wrap |
| **"Reduce motion"** | Nothing moves after 6 seconds on any of those pages, sections do not fade in, and the spine starts paused |
| **Movement without "reduce motion"**, 2.2.2 | No CSS animation is still running after 6 seconds; the spine has its pause button |

## Still to be done by hand

Nobody has done these yet. No tool replaces them:

1. **A real screen reader**, on one page of each type: NVDA with Chrome or Firefox on Windows, and VoiceOver with Safari on an iPhone. Listen to the menus, the lock screen, the AI agent's conversation as it plays, the results that appear after a button (Prior Auth Copilot, Document AI, Claim Scrubber) and a chart's table.
2. **Messages that appear after an action** (4.1.3): several tools show a result without moving the focus. Only the agent's conversation is a live region today; the rest should be heard with a screen reader before deciding which ones need one.
3. **Voice control** (Voice Control on a Mac or an iPhone, Voice Access on Windows): "click Request appointment", "click Run Copilot".
4. **A real phone** with the largest text of its settings, upright and on its side.
5. **The text of the pages:** whether each heading, link and name says what it should. A tool only sees that they exist.
6. **Between 700 and 1180 px** (tablets and small windows): the check uses 1280 and 390 px.
7. **Every state of every tool:** the check sees each page as it loads, plus the menus and the lock screen. A result panel that appears after pressing a button was looked at only where it shows on load.

A review by people with disabilities, or by an outside specialist, is the best next step for a formal opinion.

## Rules for a new page or component

- Real `<button>` and `<a>`, one `<h1>` per page, headings in order (a card title is an `h2`), and a name for every control and field that includes its visible text.
- Text at 4.5:1 or more (3:1 for large text, icons and the borders a control needs). The colour tokens of `style/input.css` pass on the site's plain backgrounds; on the dark sidebar use 60 % white or more.
- Everything works with the keyboard alone: what opens closes with Escape and gives the focus back, a dialog keeps the focus inside it (`trap_tab`), and a box that scrolls has `tabindex="0"` and a name.
- Never remove the focus ring.
- Nothing moves by itself for more than 5 seconds without a way to pause it, and nothing moves with "reduce motion".
- Nothing scrolls sideways at 320 px, and no text is cut with "…".
- A chart has its numbers as text too.
