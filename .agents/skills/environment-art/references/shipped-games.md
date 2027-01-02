# Studying shipped games and real places

Looking at how a good game built a wall saves days. It is done with notes, not with files.

## The one rule

**No asset, texture, sound or trace of another game enters the repository or a build.** Not as
a placeholder, not "for now", not redrawn over its picture. Everything that ships is original,
or CC0 with its source recorded (`origin` in the manifest, `cargo xtask assets credits`).
A screenshot you studied stays out of the repository too: keep the link and your words.

What may cross: a number, a rule, an idea of how parts join.

## Where to look

- **Tools the studio gives out.** The Witcher 3's REDkit lets an owner of the game open its
  assets ([video, 30:28](https://youtu.be/YfbHUKu8kGM?t=1828)). Follow its license: it is for
  learning and mods of that game.
- **What the developers wrote or said:** talks, articles, portfolios.
- **Analyses from outside.** Someone reads a frame and guesses. Useful, and sometimes wrong:
  the author of one of the videos below corrected himself later. Write "read from outside"
  beside such a fact.
- **Real places.** For proportion and construction they are better than any game.

## How to take notes

One page per subject. Measure, don't admire.

| Note | Example of a useful line |
|---|---|
| Source | Link and time, or book and page; who says it: the studio, or someone from outside |
| Counts | How many parts a house has, how many materials, how many textures in view |
| Sizes | The part's width, the foundation's depth, the door beside a person |
| Density | Texture size ÷ metres it covers |
| Joins | What covers the seam at the corner, at the ground, at the ridge |
| Three distances | What is modeled at 2 m, at 20 m, at 100 m |
| Repeats | How long until the same stone comes back, and what hides it |
| **So we** | What you will do here, in one line. Without it the note is a picture collection |

## What the epic's three videos say

Collected by the issues of #381; each is read from outside unless said. They are ideas to
test, not facts about the games.

| Idea | Where | In Trino |
|---|---|---|
| A plain mesh for the outline, the surface for the small relief | [44PT8XRZRGA, 10:46](https://youtu.be/44PT8XRZRGA?t=646) | Outline yes; normal maps and parallax on the PC and Web (ADR 0122), `relief_edges` where the edge is read (ADR 0124) |
| Three grades of one roof: flat, tiles on the edge only, all modeled | [YfbHUKu8kGM, 12:43](https://youtu.be/YfbHUKu8kGM?t=763) | Far, edge, near |
| Buildings go on 3 to 4 m under the ground, 6 to 8 m on hills | [4:41](https://youtu.be/YfbHUKu8kGM?t=281), [6:30](https://youtu.be/YfbHUKu8kGM?t=390) | `DEEP` in `cottage.py` |
| Openings off the grid on purpose | [1:16](https://youtu.be/YfbHUKu8kGM?t=76) | Stage 2 |
| More wear at the foot, where the weight is | [23:55](https://youtu.be/YfbHUKu8kGM?t=1435) | `age` in `cottage.py` |
| Drawings from the front and side, modeled one to one | [38:13](https://youtu.be/YfbHUKu8kGM?t=2293) | `ref_tools.elevation` |
| The stones run around the corner | [oUeOo5ESftc, 7:15](https://youtu.be/oUeOo5ESftc?t=435) | `stitch_corner` in `tools/blender/arch_tools.py` |
| A wall is a segment and an end along a curve | [44PT8XRZRGA, 11:38](https://youtu.be/44PT8XRZRGA?t=698) | A kit's run (ADR 0126), or Array |
| No texture over 1024 in a whole town, many of 512 and 256 | [oUeOo5ESftc, 11:08](https://youtu.be/oUeOo5ESftc?t=668) | `[art] texel_density` and `max_texture` (ADR 0120) |
| The repeat shows from far, and plants hide it | [YfbHUKu8kGM, 37:41](https://youtu.be/YfbHUKu8kGM?t=2261) | Tint, things in front; plants by rules (ADR 0130) |
| Inside and outside are two sets of models | [oUeOo5ESftc, 2:05](https://youtu.be/oUeOo5ESftc?t=125) | Two models, a cell, `Portal(open: false)` (ADR 0133) |
