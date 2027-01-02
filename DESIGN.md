# Leo Code design

How Leo Code looks and behaves, on the Mac and on the phone page. Read it before changing any screen or drawing a mockup, and go through **Before you show it** at the end.

**Who it is for:** people who have never used a coding agent and developers who use several. The first look is simple; the detail is one click away for whoever wants it. Calm, minimal, grouped: Apple's hierarchy with T3 Code's flatness. Flat still has character, which comes from clear hierarchy, real logos and the pixel animals.

**What it asks of people:** as little as possible. Agents do the work and choose the steps, and a person can always say no to one. A person gets one short message about the result, and one click for the next thing (fix, push, merge).

## Surfaces

- Flat by default. A fill or border means it floats (menu, dialog, toast, overview card), takes input, or is selected. Never put a gray block behind or around text to point it out.
- Separate rows with hairlines and groups with space. One container deep: a card holds rows.
- A section name is a small muted label above its rows.

## Sizes

Logical points, from `src/theme.rs` and `src/ui/widgets.rs`. Use the shared helper where there is one; it carries the padding.

| Thing | Value |
| --- | --- |
| Interface font | SF Pro by default, slightly heavier than regular; the person can change it. `medium()` for titles and names. SF Mono for code and commands |
| Text | 14 titles and body, 13 buttons and menus, 12 notes and section names. Chat text starts at 14 and the person can change it |
| Spacing | 8 between related things, 24 between groups, 20 at a page's left and right edges |
| Row height | 28 in menus, 44 to 56 in lists |
| Corners | 8 controls, 10 menus, 14 dialogs |
| Text box | `text_field`: thin outline, no fill, 12 at the sides, 8 above and below. One that scrolls uses `tall_field`, so the outline stays put |
| Dialog | `dialog`: 24 all round |
| Width | 760 for reading, 980 for wide lists, both centered |
| Motion | `FAST` 0.12 s, `BASE` 0.18 s, `SLOW` 0.24 s |

## Color

- The app is black, white and neutral gray. Color says one of two things: what state something is in, or whose it is.
- **State:** blue (`running`) is work in progress, amber (`warn`) needs the person, checks are `orange` while running and then `good` or `bad`. Review findings go `bad`, `orange`, `warn`, `link` from critical to low. `good`, `bad`, `warn`, `merged` and `link` mark branches, pull requests, checks, line counts and limits. Rules show blocked, asked and allowed in color.
- **Identity:** provider logos in their own colors (Claude's is orange), a project's colored two letters, GitHub label colors, file-type icons, and one color per commit author (`theme::author_color`).
- Every other icon is muted. If everything pops, nothing does.

## Hierarchy

- The most important thing on a screen is largest, centered or first. One primary (white) button per screen; each action appears once.
- In a row, the icon, title, detail and status share one center line, and controls share one right edge. What opens under a row starts where the row's title starts.
- Status is a colored word where the eye already looks, such as the time slot of a row.
- Use few words. An icon replaces a label when its meaning stays obvious.

## Things stay put

- A title, toggle or button keeps its exact place when the view under it changes. Switching List to Board moves the content, never the header.
- Opening, loading, hovering or focusing something leaves everything above it still.
- Controls act while they are being used: dragging a slider changes the app during the drag, and the knob stays under the pointer.
- Motion is short and explains a change. It is off when the person reduces motion.

## Patterns

| Need | Use |
| --- | --- |
| A setting | Name on the left, control on the right, hairline between rows. One short line sits under the name when the choice has consequences. An ⓘ appears only where the name alone could confuse someone, and clicking it opens the explanation. An undo arrow appears once it differs from the default (`setting`, `switch_setting`, `setting_choice`) |
| Pick one of any number | Dropdown. Side by side only where the owner asked for it: Comment / Ask agent on a pull request, List / Board, Cost / Tokens / Limits and the model picker |
| Dropdown | Page black, thin outline, tight 28-point rows, up to 8 before it scrolls, lined up with its button. The button shows what is picked (`drop_list`) |
| Filter a list | One dropdown per thing to filter, its choices drawn with their real logo, picture or label color |
| Turn several on or off | The same dropdown, with a checkmark on each one that is on. It stays open while picking, and its button names what is on |
| Add or edit an item in a list | The row opens in place and saves as it changes. A new one opens at the top of the list with Add and Cancel. No modal |
| A text box | Thin outline that turns white while typing, no fill (`text_field`). Only the chat message boxes keep their fill |
| Switch views in a panel | Underline tabs |
| A page with nothing in it yet | Centered icon, title, one line and the white action, with example cards side by side under it |
| One empty section among several | A single muted line |
| Something that failed | What happened and what to do next, where it happened |
| A note about the whole page | A small footnote |
| Numbers (usage, cost) | A large headline figure, then a chart, then grouped detail, colored by provider |
| A dangerous action | Red text on a gray button, then a dialog that says what is lost |

## Real things, drawn as themselves

- Use the real picture: project logos when a project has one, GitHub profile pictures, and the real logos of providers, editors, Linear and Jira. Use the white version where the logo would vanish on black.
- Show only real data. A count, graph or status that is not known yet shows as loading or is left out.
- Pixel animals and captains are part of the product. Each is centered in the same square at the same size, with no box behind it; selection highlights the whole row. Use them and icons where others would use emoji.

## Sidebar

- Actions, captains and projects are separate groups. A project's threads hang off a thin line under it.
- A working thread keeps its second line.
- Plan limits live in the Usage window beside Settings.

## Everywhere

- Every feature works with every provider: Claude, Codex, Antigravity and Copilot. General settings name no provider or model.
- Each feature has a way to use it on the phone, under the same rules, with targets big enough for a thumb.

## Working on a design

- Change only what was asked. A request about one element leaves the rest of the screen as it is; mention anything else you would change.
- A new screen or a new look gets a mockup first, drawn on a picture of the real current screen, and waits for a yes. A fix to something that exists is built and shown before and after.

## Before you show it

Look at the running screen, not the code, in every state it has: empty, loading, full, open, failed.

1. Everything that should line up does: titles, row text, right edges, icon centers.
2. Nothing is clipped, squeezed or touching an edge, in a narrow window and with long names.
3. Switch every view and open every menu: only the content moves.
4. Only state and identity have color, and one thing stands out first.
5. Each word, line, border and button earns its place. Remove the ones that do not.
6. The parts nobody asked about look the same as before.
