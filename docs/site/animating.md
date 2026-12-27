# Animating

## Keys

A key is a note that says "on this frame, this is how things are". Fanimate fills in every frame between your keys.

- Go to a frame and change something (move a layer, turn a bone, change a colour). That sets a key.
- On frame 0, the rest pose, a change applies to the whole animation instead.
- Points of a drawing can have keys too, so a shape can change over time.

## The timeline

- Drag keys to change their timing. Drag several at once to move a whole action.
- Hold **Alt** while dragging to copy keys.
- **Ctrl+C** and **Ctrl+V** copy and paste keys.
- Press **Space** to play.
- **Ctrl+Shift+A** selects all the keys of the selected layers.
- **Clear Keyframes** removes keys after a frame, before it or between two.

## How a key moves on

Right-click a key to choose how it moves to the next one. The mark on the timeline shows which:

- **Smooth** (round, amber): soft and natural.
- **Linear** (blue diamond): even speed, like a machine.
- **Step** (red square): holds, then jumps. Good for snappy, hand-drawn timing.
- **Ease in, ease out**: start or end gently.
- **Overshoot, bounce, elastic**: lively moves that go past the mark and settle.

## The graph

**Window › Graph** shows one property as a curve. Drag a key up or down to change its value, or sideways to change its timing. **Custom curve** gives you two handles to shape the move exactly.

## Ready-made movements

Got a rigged character? **Animation › Add Movement** animates it for you: **Walk Cycle**, **Run Cycle**, **Jump**, **Idle**, **Talk Gesture**, **Wave**, **Blink** or **Bounce**.

- Movements find the body parts by the bone names, so name your bones (or use Auto-Rig).
- You get ordinary keys, so you can change anything afterwards. Undo takes the whole movement away.
- Add one after another and the feet stay planted where they join.

## The camera

To use camera keys on a layer, copy them and choose **Paste Camera Keys onto Layer**. **Pin Layer to Screen** keeps a layer still while the camera moves.

The **Camera** tools in the toolbar move, zoom and turn the camera. The camera takes keys like everything else.

**Animation › Camera Move** pushes in, pulls out, pans or frames a layer in one step.
