# How YAPP moves: rules to check every change against

**The one rule:** whatever changes its place, size or state shows the way there. Nothing just jumps.
It may jump only while typing, while reading, when arrow keys move through a list, and when the system asks for less motion.

**Every change of state**
- [ ] One thing that becomes another is the same shape all the way: field into AI field, bar into call, card into page. Never two that fade over each other.
- [ ] What belongs together moves as one: the switch's pill, its words' colour and the field it opens start in the same frame.
- [ ] It does the same by mouse, by keyboard and by shortcut.
- [ ] It can be turned round half-way, and goes on from where it is, with the speed it has.
- [ ] It never holds up a click or a key. The new state counts from the first frame.
- [ ] When something grows, shrinks or leaves, its neighbours slide to their new place.
- [ ] Whatever opens comes out of what was pressed, and goes back there.

**Which movement for what**

| What | How | Time |
|---|---|---|
| Press | box 2 points smaller, a little paler. Text stays | 60 ms down, 220 back |
| Colour | straight change, together with its shape | 160 ms |
| Menus, toolbars, small things | spring, hardly past its goal | 240 to 300 ms |
| Switches and tabs | one pill, its front edge ahead of its back edge | 220 and 340 ms |
| Field, call, page | spring | 380 to 500 ms |
| A card that grows into its page | spring; its picture comes along to where the page has it | 480 ms |
| A page back into its card | spring, never past it | 400 ms |
| The light round a field | runs round its edge both ways from the agent that's asked, then breathes | 900 ms, gone in 150 |
| The light, from one thing the agent does to the next | spring, never past it; nothing of it is cut | about 1 s |
| An agent's ball, from the field to its entry, as you ask it | spring; grows on the way, and the name and words come as it gets there | 500 ms |
| A picture you send | in pieces where its message will be, each once that much has gone up. The message takes their place, and its name and words open above them | 160 ms a piece, all that come at once within 300 |
| A message that comes | the chat makes room and it shows there, those above slide up. Not for what was only caught up on | 340 ms, a high one up to 600 |
| Long trips | spring on a low arc, longer the further | up to 600 ms |
| Leaving | fast start, soft end, no bounce | 150 ms, always quicker than coming |
| Groups | one after the other, 18 to 40 ms apart | under 300 ms in all |
| Tooltips | by pointer and by keyboard: first after 450 ms, the next at once | no movement |
| Numbers | digits roll, only those that change | 300 ms |

**An agent at work**
- [ ] Waiting shows the work, never only a turning sign. Under one second it shows nothing at all.
- [ ] Only real steps and real counts. No total that isn't known, no added waiting.
- [ ] The ball is the agent. It travels to its work, and a small one stays in the list and the field and does there what the agent is doing.
- [ ] Each kind of work has one movement of its own, held for at least 0.6 s. Changing is the same dots in a new order.
- [ ] When it needs a yes, everything stops and waits, and one sees for whom.
- [ ] Trouble is calm amber, and the way round it is shown.

**At rest and for everyone**
- [ ] Nothing moves, and nothing is drawn, when nothing happens. Only an agent really at work may loop. A test goes over the app's places for that (`apps/desktop-gpui/src/at_rest.rs`): a new place gets its line there, and what draws on purpose its reason and how often.
- [ ] **One exception: the light round the field that asks an agent is alive at rest.** A breath takes 7 s. It has a limit: 15 pictures a second at the most, none once nobody did anything for 30 seconds, none while the window isn't in front or something lies over the field, and none with less motion asked for. Nothing else gets this. Its tests are `ai_field/light/tests.rs` and `ai_field/tests/lives.rs`.
- [ ] What the light does is what the agent does, as the server told it: it thinks, it builds, it has helpers, it waits for you, it's done. Never by a clock that only looks like work.
- [ ] That it waits for you, and that it's done, is also said in words with a sign. Never by the light's colour alone.
- [ ] With less motion asked for, things stand in their new place at once and only fade.
- [ ] Everything works by keyboard, and the keyboard's place is always visible.
- [ ] A screen reader hears the headline now and then, not each step.

**What our app can draw:** place, size, see-through, colour, corners, soft shadows, outlines. It can't blur what's behind, turn or scale a whole panel, or cut content by round corners. Don't design with those.
