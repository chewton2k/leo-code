# Leo Code design

How Leo Code should look and behave. Read this before changing any screen or drawing a mockup.

The goal: a developer tool that a first-time user understands at a glance. Calm, minimal, grouped, professional. Think Apple's and Meta's hierarchy with T3 Code's flatness.

## Surfaces

- Flat by default. A background or border means one of three things: it floats (menu, modal, toast, overview card), it takes input, or it is selected.
- Never put a card inside a card. Separate content with space and hairlines.
- Lines go between rows. Section names are small muted labels, not headings with rules around them.
- Corners are rounded. Containers and text boxes have generous padding. Nothing is squeezed, clipped or cut off.

## Color

- Monotone: black, white and grays. Never a blue or warm tint.
- Color only carries meaning. Blue (`running`) is work in progress, amber (`warn`) needs you, checks are `orange` while running and then `good` or `bad`, review findings go `bad`, `orange`, `warn`, `link` from critical to low, and `merged` and `link` mark those states. Provider colors only identify a provider in data.
- Color should guide the eye quietly. If everything pops, nothing does.
- All values come from `src/theme.rs`.

## Hierarchy

- One screen, one story: the most important thing is largest, centered or first.
- One primary (white) button per screen. Everything else is a gray button, a text button or a row.
- Never show two buttons that do the same thing.
- Status is a colored word where the eye already looks, such as the time slot of a row.
- In a row, the icon, title, detail and status sit on one centered line. Text never rides higher or lower than its icon.
- Group related things; give groups more space than the rows inside them.
- Fewer words. An icon replaces a label when the meaning is still obvious.

## Patterns

| Need | Use |
| --- | --- |
| A list of things | Rows with hairlines between them |
| Pick one of a few | Segmented control |
| Turn several on or off | Checked gray chips, not a row of white buttons |
| Switch views in a panel | Underline tabs, so they do not look like a choice control |
| A page with nothing in it yet | Centered icon, title, one line and the white action |
| Ways to start | Example cards side by side under the centered empty state |
| One empty section among several | A single muted line |
| A note about the whole page | A small footnote, not a banner |
| Numbers (usage, cost) | A large headline figure, then a chart, then grouped detail, color-coded by provider |

Do not turn a centered, side-by-side layout into a vertical list just to make it flatter.

## Characters and icons

- Pixel animals and captains are part of the product. Keep them.
- Every portrait is centered in the same square, at the same size, with no box or background behind it. Selection highlights the whole row.
- No emojis.

## Sidebar

- Actions, captains and projects are separated by hairlines.
- A working thread keeps its second line.
- Plan limits stay in reach, in the Usage window beside Settings. The side panel does not repeat them.

## Motion

- Short and consistent. No flicker, jumps or layout shift.

## Everywhere

- Every feature and usage screen covers every signed-in provider: Claude, Codex and Antigravity.
- The phone page follows the same rules as the desktop.
- Do not force a workflow on the person.

## Process

- Mock up on a screenshot of the real current screen and get approval before building.
- Change only what was asked. A request about one element does not redesign the rest.
- Check the built screen on screen against the approved mockup.
