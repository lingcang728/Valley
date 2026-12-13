# Hex v3.8.1: Valley recording and Windows paste adaptations

Upstream: [anomalyco/hex @ 48df8ee](https://github.com/anomalyco/hex/tree/48df8ee66f84a9aff86f8dfecb386b3daf4fd06c).

- `src/transcription/pause_segmenter.rs`: dictation pause lengths, adaptive floor and midpoint rule, adapted for the existing raw-rate 20 ms frames. Valley's optional detector only proposes boundaries; it never discards samples.
- `src/paste/clipboard_restore.rs`, `src/windows/paste.rs` and `src/dictation/paste_target.rs`: generation/sequence policy for back-to-back pastes, shell exceptions and foreground window identity. Valley adds UI Automation field checks and conservatively refuses unsupported clipboard formats.
- `src/dictation.rs` and `src/audio/interruption.rs`: warm on capture and salvage on stream failure, implemented in Valley's own decoder and recorder. No upstream runtime or audio assets included.

The following license applies to the upstream portions. Valley modifications are distributed under the repository license.

```text
MIT License

Copyright (c) 2026 Christopher Langton

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
