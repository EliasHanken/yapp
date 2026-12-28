# What opens

What you've seen before is whole in the first frame after the click, before the server has
answered anything ([#838](https://github.com/EliasHanken/yapp/issues/838)). A test holds
every change to it (`apps/desktop-gpui/src/first_frame_tests.rs`), again in the same run and
after a new start. It compares everything the frame says with what stands there once all
answers are in, and counts requests. It measures no time, so a slow computer can't fail it.

    cargo test -p yapp-gpui --lib first_frame_tests

| Opening | Missing from the first frame before | Now | Requests, at most |
|---|---|---|---|
| Someone's card | nothing | nothing | 4 |
| A channel with its details | the pinned messages, each time | nothing | 10 |
| The people of a workspace | nothing | nothing | 8 |
| The settings | nothing | nothing | 7 |

Requests are those the made-up server gets, with what a new start still asks for. Raise a
limit only for something worth the wait.

Not in the first frame, on purpose: what you may do, such as Actions for someone or their
Roles button. That goes by what the server just said.

Not yet kept from one start to the next: a channel's panels and its pinned messages. Their
tabs and rows come with the answer the first time you open the channel.

The test doesn't look at pictures or colours, or at how long reading this device's store takes; the
cards' pictures have tests of their own (`profile_card/opening/at_once_tests.rs`).
