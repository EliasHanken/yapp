# Hover surfaces

A hover surface is anything that appears because the pointer is over something: a
message's toolbar, a tile's star, a row's buttons. Each one follows these rules, so the
pointer never chases a control that runs away.

1. **It stays while the pointer is on it,** not only while the pointer is on what it
   belongs to. A surface that reaches outside its owner's bounds (the message toolbar
   sits half above its row) keeps itself shown with its own hover, and doesn't rely on
   the owner's hover alone.
2. **It blocks what's beneath it.** It occludes (`.occlude()`), so the element under it,
   such as the message above, doesn't light up or show its own surface while the
   pointer is on this one.
3. **Its owner stays lit while the pointer is on it,** so it's always clear what the
   surface acts on.
4. **A pending action holds it open:** a delete waiting for its second click, or an open
   menu that came from it.
5. **Where it can, it lives inside its owner's bounds.** Overlapping a neighbour is
   allowed (it keeps rows compact) only together with rules 1 to 3.
6. **The hit area is at least the size of what you see,** and small handles get a band
   wider than their visible mark (the call stage's resize edge is 10 px tall for a 4 px
   bar).

In code: keep the "is the pointer on it" state on the view (for example
`Shell::over_toolbar`), decide visibility in a small pure function with a test (for
example `message_actions::toolbar_held`), and pair `.occlude()` with `.on_hover`.

Not yet covered: a short grace period before hiding, for a pointer crossing a gap on its
way to the surface. Add it if a gap appears between an owner and its surface.
