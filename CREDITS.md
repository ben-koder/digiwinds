# Credits

DigiWinds rests on other people's work: recordings, research, open software and old tunes.

## Recordings

No recording is part of this repository or of a build. Recordings were used to fit and to check
the numbers in the sounds.

| Source | Used for | Terms |
|---|---|---|
| [University of Iowa Musical Instrument Samples](https://theremin.music.uiowa.edu/MIS.html) | Fitting the spectral, waveguide and hybrid winds and brass: tone, levels, tonguing | The site lets anyone use them for any project, without restrictions |
| [Philharmonia Orchestra sound samples](https://philharmonia.co.uk/resources/sound-samples/) | Accents and slurs; low notes of the French horn and notes of the oboe and bassoon | Free to use, also commercially, but not to be sold or passed on as samples or as a sampler instrument; none are passed on here |
| [ChoraleBricks](https://zenodo.org/records/20849469): S. Balke, A. Berndt and M. Müller, "ChoraleBricks: A Modular Multitrack Dataset for Wind Music Research", TISMIR 8(1), 2025, [doi:10.5334/tismir.252](https://doi.org/10.5334/tismir.252) | Judging sounds against players they were not fitted to | CC BY 4.0 |

## Research

The engines are written from published descriptions of how wind instruments work. The full list
is in [the theory document](Documentation/modeling-theory-and-fitting.md#9-references). Most
is owed to:

* A. H. Benade; N. H. Fletcher and T. D. Rossing; A. Chaigne and J. Kergomard; M. Campbell,
  J. Gilbert and A. Myers: the books on how these instruments sound.
* J. O. Smith III, *Physical Audio Signal Processing*, and M. E. McIntyre, R. T. Schumacher and
  J. Woodhouse: digital waveguides and self-sustained oscillation.
* J.-P. Dalmont, Ph. Guillemain, J. Kergomard, A. Almeida, C. Vergez, R. Caussé, A. Hirschberg,
  B. Fabre, S. Adachi and M. Sato and their co-authors: models of reeds, lips, jets and tubes.
* N. Szwarcberg, T. Colinot, C. Vergez and M. Jousserand: losses at the register hole.
* The [UNSW Music Acoustics](https://www.phys.unsw.edu.au/jw/basics.html) pages of J. Wolfe and
  colleagues.
* A. de Cheveigné and H. Kawahara (YIN pitch estimation), J. A. Nelder and R. Mead (simplex
  search), M. R. Schroeder (partial phases), R. Bristow-Johnson (Audio EQ Cookbook).
* J. Chowdhury (antiderivative antialiasing), V. Lazzarini and J. Timoney (modified FM), H. Oyama
  (nonlinear behaviour in digital ladder filters).

## Projects that gave ideas

No code of these was copied.

* [OpenHorn](https://github.com/gazillion101/openhorn) (Apache-2.0): a close relative of the
  waveguide engine, and the idea of a simulated player between the keys and the model.
* [AerophoneEditor](https://github.com/ericdano/AerophoneEditor),
  [aerophoneCompanion](https://github.com/wrongwaycorrigan/aerophoneCompanion) and
  [Holophonor](https://github.com/Mhsbrian/Holophonor): facts about how an Aerophone speaks.
* [Instrumenta](https://instrumentaonline.com): tuning references and licence fields for sounds.

## Music

The [demo pieces](demos/README.md) are "Morning Mood" by Edvard Grieg, "When the Saints Go
Marching In" (traditional) and "Aura Lee" by George R. Poulton. All three tunes are in the
public domain; the arrangements were made for DigiWinds.

## In the builds

* [Archivo](https://github.com/Omnibus-Type/Archivo), the web app's typeface, by Omnibus-Type:
  [SIL Open Font License 1.1](apps/web/src/fonts/archivo-LICENSE.txt).
* [asio-sys](https://github.com/RustAudio/cpal) (Apache-2.0), kept in `third_party/asio-sys`
  [with changes](third_party/asio-sys/PATCHED.md).
* The Rust crates and npm packages DigiWinds is built from, among them
  [cpal](https://github.com/RustAudio/cpal), [midir](https://github.com/Boddlnagg/midir),
  [btleplug](https://github.com/deviceplug/btleplug), [ratatui](https://ratatui.rs) and
  [Angular](https://angular.dev). Release packages and the demo site carry their licence notices.
* AppImages start with the [AppImage runtime](https://github.com/AppImage/type2-runtime) (MIT).
* Windows builds with ASIO contain parts of the Steinberg ASIO SDK, used under the GPL
  ([notice](packaging/windows/ASIO-NOTICE.txt)).

## Names

Akai, EWI, Roland, Aerophone, Raspberry Pi, ASUS, ROG Ally, Steinberg, ASIO and other product names
belong to their owners. They are used only to say what DigiWinds works with. DigiWinds is not
affiliated with or endorsed by any of them. Akai's factory sound bank is not included.
