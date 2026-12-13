# Hex: Chinese text formatting and dictation evaluation

Valley adapts the CJK punctuation and token-boundary rules from
[Hex v3.8.1](https://github.com/anomalyco/hex/tree/48df8ee66f84a9aff86f8dfecb386b3daf4fd06c),
`src/transcription/cjk_spacing.rs` and `src/dictation/style/cjk.rs`, in
`app/src-tauri/src/text/cjk.rs`. The scanner also handles Windows paths and
shares byte ranges with the dictionary. No OpenCC data or library is included.

The one-shot stage comparison and synthetic tests are new Valley implementations
inspired by Hex's `src/history/versions.rs` and `scripts/vocabulary-eval.py`.
They do not use Hex's stored history, recordings, voice samples or manifests.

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
