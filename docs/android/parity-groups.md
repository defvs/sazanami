# Parity: groups and links (ui-set)

The desktop's private groups (`GroupsPane.qml`, the New group, Join a group and Invite prompts in
`PromptWindow.qml`, File → New Group… / Join Group…) and link handling, against the Android app
(`android/app/src/main/kotlin/io/github/defvs/sazanami/groups`). Status: done, partial, missing, or not applicable.

## Groups

| Desktop | Android | Status |
|---|---|---|
| New group… / Join group… (pane buttons and File menu) | buttons on the Groups page; the Library menu's New group and Join group | done |
| Groups table: icon, name, members (joined only), state words | one row per group: "N members" and the state (Waiting for the founder, the refusal's reason, Removed, Founder) | done |
| Refreshed every 5 s | same, for the list and a group's page | done |
| Selected group: members, Invite…, Remove, leave button | a group's own page (`Route.Group(id)`) | done |
| "Invite valid until <date>" while joining | same | done |
| Members: avatar, name (link), fingerprint, Online, Founder / You; removed hidden | rows with an online dot, "Founder · You · Online"; a tap opens the user page | done |
| Founder's Remove, "Remove <member> from <group>?" | Remove on each removable member's row | done |
| Stop joining / Leave group / Forget group, "<Verb> <group>?" (Leave in the question) | the top bar's menu (joined) or a button (joining, refused, removed) | done |
| Folder row: path, Change… | same, through the folder picker | done |
| Founder has no leave button | same | done |

## Prompts

| Desktop | Android | Status |
|---|---|---|
| New group: "New group", Name, Create; then the group and the Invite prompt | dialog (`Route.GroupNew`); then the group's page and the Invite dialog | done |
| Join a group: "Join a group", "sazanami://join/…", Join; filled from a handed-over link | dialog (`Route.GroupJoin(link)`), prefilled from a link; the node's refusal (bad link, expired, already in) under the field | done |
| Invite someone to <group>: Their name, Make link | dialog (`Route.GroupInvite(id)`) | done |
| Invite link: read-only field, Copy; "For <name>; works once, until <date>" | the link with Copy, Share… and Cancel invite, and the same note | done |
| Invites table: For, Made, state (Open until, Used by, Expired, Cancelled); a selected open one shows its link | rows; a tap on an open one opens a sheet with its link, Copy, Share… and Cancel invite | done |
| Cancel invite (no question) | same | done |

## Links

| Desktop | Android | Status |
|---|---|---|
| Join link handed over (`sazanami://join/…`) opens Join a group | intent filter: VIEW `sazanami://join/…` opens the Join dialog prefilled | done |
| Follow link (`sazanami://follow/…`) | VIEW `sazanami://follow/…` opens Following and trusts with the link in the field | done |
| (none) | Share-in: text shared to Sazanami (SEND text/plain) opens the first link it holds; a text without one says "No Sazanami link in the shared text." | done |
| Copy of a link | Copy, and Share… through the share sheet | done |
| https links | none: links stay `sazanami://` (no domain to verify) | n/a |

## Decisions

- **A group is a page.** The desktop's table with a selected group's box becomes a list and one page per group, the
  phone's usual pattern.
- **Prompts are dialogs** (Navigation 3's dialog scenes), so a deep link can open Join over whatever is on screen.
- **Leave in the menu** for a joined group, so it is not a big red button under the members; a joining, refused or
  removed group shows Stop joining or Forget as a button since that is what the page is for.
- **Share… for links.** The phone's way to hand a link over is the share sheet; Copy stays.
- **Links while in the first start** are dropped (the navigator's `reveal`); the user opens them again after.
- **Act as** for New group and Join a group: an "As <name>" choice in the dialog when the node has more than one
  active identity (the desktop uses the app-wide identity).
- **Refusals** are shown as the node words them, as the desktop does, with a capital first letter as error lines
  have on Android.
- **Share-in without a link** says so in a toast posted through the application, since the activity that got the
  shared text may already be gone.
- **Group nodes behind an emulator.** A phone-founded group's invite lists the phone's own addresses; an emulator's
  are not reachable from its host, so the desktop test joined through `adb emu redir` and a loopback address added to
  the link by hand (a test-only step: on a real phone the listed LAN addresses are reachable from the same network).
