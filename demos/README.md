# Pieces for the demo

Three pieces that show what the instruments can do. The page plays them, and so does
`dw-sound` through the page it serves; `dw-lab demo` renders them. Nothing is a recording:
every note is played by a DigiWinds engine, through simulated players.

| File | Piece | Why it may be here |
|---|---|---|
| `morning-mood.json` | "Morning Mood", Edvard Grieg, from *Peer Gynt* (1875) | Grieg died in 1907: public domain |
| `saints.json` | "When the Saints Go Marching In", traditional | A spiritual without a known author. Later arrangements of it are protected; none was used |
| `aura-lee.json` | "Aura Lee", George R. Poulton (1861) | Public domain. "Love Me Tender" (1956) uses the same tune; nothing of what that song added is here |

The arrangements, the solo in the second and the chords of the third were written for
DigiWinds and are under its licence. The tune of the first was compared with a public MIDI
file of the score, and that of the third with another; no file of others is included.

## How a piece is written

A JSON file: about the piece, `tempo` as `[beat, beats per minute]`, `swing` (where the
second half of a beat begins, 0.5 if absent), `looseness` (how much the players scoop), the
`suggested` sounds for the lead, the `lead` and the `band`. A line is a list of texts:

| | |
|---|---|
| `C#5:1.5` | a note with its beats, which hold until the next note that says |
| `r:2` | a rest |
| `( … )` | a slur |
| `.` `-` `>` `/` `\` after a note | short, held to its end, accent, from below, falling off |
| `pp` … `ff`, `<` | loudness; `<` moves to the next one gradually |
| <code>&#124;</code> | a bar line, which must fall on one |
| `@name` | a phrase from `phrases` |

The lead is written at concert pitch and moved by octaves to suit the instrument that plays
it. `strike` makes a band part die away like something struck. The two sounds in
`demos/sounds` are patches of the synth, for keeping time.
