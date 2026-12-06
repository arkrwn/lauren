# Third-party attribution

Lauren's own code is licensed under [Apache-2.0](LICENSE). Third-party code
keeps its applicable license terms. When adapting code, record its source
path and pinned revision here, include the required notice text, and preserve
required headers in the affected files.

[Dependency license notices](DEPENDENCY-LICENSES.txt) cover the locked Cargo
dependency graph for the macOS and glibc Linux release targets.

## Attribution index

| Component | Use in Lauren | Source and revision | License |
| --- | --- | --- | --- |
| Reconnect backoff | Adapted code in `src/reconnect.rs` | [Moltis, `crates/slack/src/socket_reconnect.rs` at `8a12400d`](https://github.com/moltis-org/moltis/blob/8a12400d/crates/slack/src/socket_reconnect.rs) | [MIT](#reconnect-backoff) |
| WhatsApp client and workspace crates | Linked-device transport, SQLite backend, and inbound durability hook | [Version 0.8.0 at `f326af669b36263a23ecbf682ab64580098b1faa`](https://github.com/oxidezap/whatsapp-rust/tree/f326af669b36263a23ecbf682ab64580098b1faa) | [MIT](#whatsapp-linked-device-dependencies) |
| SQLite | Bundled database engine | [SQLite 3.54.1 amalgamation](https://www.sqlite.org/src/info/555e07ef33f69a0957d24d8e555b702464a1) in `libsqlite3-sys` 0.40.0 | [Public domain](https://sqlite.org/copyright.html) |
| Curve arithmetic | Included in the linked crypto component | Linked-device dependency stack above | [BSD-3-Clause](#curve-arithmetic) |
| Onboarding reveal | Modified layout and staggered reveal CSS in `src/portal/style.css` | [Nod, `welcome.css` at `ff4ce8c`](https://github.com/n8n-io/nod/blob/ff4ce8cd29df51b9ef34553a3a534f1710696974/src/web/pages/onboarding/steps/welcome.css) | [Apache-2.0](LICENSE) |

## Full license notices

### Onboarding reveal

Nod. Copyright 2026 n8n GmbH.

This product includes software developed at n8n GmbH (https://n8n.io/).

The adapted CSS is distributed under [Apache-2.0](LICENSE). Only the design CSS
identified above was adapted; no brand assets or speech components are included.

### Reconnect backoff

MIT License

Copyright (c) 2025 Fabien Penso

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

### WhatsApp linked-device dependencies

MIT License

Copyright (c) 2025 João Lucas de Oliveira Lopes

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

### Curve arithmetic

Copyright (c) 2016-2021 isis agora lovecruft. All rights reserved.
Copyright (c) 2016-2021 Henry de Valence. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

1. Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright
notice, this list of conditions and the following disclaimer in the
documentation and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS
IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED
TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED
TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

## Astryx

The portal chat composer, transcript, and artifact layout adapt the
[AI Chat Conversation template](https://github.com/meta/astryx/blob/74e274b4a394c3e71eb54a1921f358dc1c488183/packages/cli/assets/templates/pages/ai-chat/page.tsx)
from Astryx, Copyright (c) Meta Platforms, Inc. and affiliates. Its
[MIT license](LICENSES/Astryx-MIT.txt) is retained. The adaptation uses the
portal's existing HTML, CSS, and browser JavaScript rather than installing
the Astryx React runtime. Lauren supplies its own model operations, state,
and theme.
