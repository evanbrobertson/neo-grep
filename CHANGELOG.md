# Changelog

## [0.1.1](https://github.com/evanbrobertson/neo-grep/compare/neog-v0.1.0...neog-v0.1.1) (2026-12-13)


### Bug Fixes

* **neog:** print the crate version in --version and --help ([0b2f6f6](https://github.com/evanbrobertson/neo-grep/commit/0b2f6f6fe35aaa40cca0a186db4a782ac24d27f5))
* **site:** let the Cloudflare Web Analytics beacon load under the CSP ([4a9f1ed](https://github.com/evanbrobertson/neo-grep/commit/4a9f1ed8d1a8c33ebcc01eae372d527868f263af))

## 0.1.0 (2026-12-13)


### Features

* **bench:** corpus presets, parity-checked xtask bench, build-pgo, Criterion benches ([7d66540](https://github.com/evanbrobertson/neo-grep/commit/7d665401ddfe2034d5b068e44c1959d52f7374cc))
* **bench:** warn when a syscall hook makes openat dearer than openat2 ([7237320](https://github.com/evanbrobertson/neo-grep/commit/7237320cfc70409067503169a28be9d0ef8d28dd))
* **common,printer,neog:** let a printer say it ignores match spans ([da7c762](https://github.com/evanbrobertson/neo-grep/commit/da7c762f6ea85c285d3c16b0fc75fe2a91f31cd9))
* **flags:** table-driven rg 16.0.0 command-line parser ([9e7171c](https://github.com/evanbrobertson/neo-grep/commit/9e7171cb754830938e7ca08a6c5638ab6ac0453e))
* **ignore,walk:** implement the ignore engine and the parallel walker ([86372fb](https://github.com/evanbrobertson/neo-grep/commit/86372fbbdd1f6c1e0caf7fa7fbc8af9fd3a975f0))
* **neog:** wire the binary end to end and gate hot-path allocations ([6a35015](https://github.com/evanbrobertson/neo-grep/commit/6a350150a50b862ebc21ff0c9dafcff4049d454a))
* **printer:** add standard, summary and JSON printers with rg parity tests ([50c72c6](https://github.com/evanbrobertson/neo-grep/commit/50c72c6eeef3819b0282844b82dfe84ec2c92ade))
* **printer:** let the searcher write plain lines itself ([60a5477](https://github.com/evanbrobertson/neo-grep/commit/60a54776d11db1c56a6885b3e41dac07f0d091e6))
* **regex,search:** custom safe-Rust engines with differential fuzzing ([5129030](https://github.com/evanbrobertson/neo-grep/commit/5129030bdeebda54b3bc71fc8ac238600e35081f))
* scaffold neog workspace and freeze neog_common contracts ([8090184](https://github.com/evanbrobertson/neo-grep/commit/809018483397230430c4c3e15e75c797f35d3959))
* **search:** finish search engine behavior and differential suites ([ea8bd4c](https://github.com/evanbrobertson/neo-grep/commit/ea8bd4c9351ab6ae6456591427b6029f18dced57))
* **search:** search one large file in chunks on several threads ([9083b97](https://github.com/evanbrobertson/neo-grep/commit/9083b97043bd23bc820d0b0b72099b203c6621f3))
* **site:** add a "Powered by the oxabl-project" section with the engine sphere ([fdd9b75](https://github.com/evanbrobertson/neo-grep/commit/fdd9b7522ac1828c84736569fc5b9f980e37c7e8))
* **site:** add a pink-shadow arrow cursor and a matching hand for links ([d744a0a](https://github.com/evanbrobertson/neo-grep/commit/d744a0a41b8cd64d709a0cc4ce950882c890314b))
* **site:** compact the sticky header on phones ([b0c4010](https://github.com/evanbrobertson/neo-grep/commit/b0c4010fca3542e129cb2528e1ecd8fab1ada463))
* **site:** replace the cyan square with a steel plate and a neon match line ([51cbc12](https://github.com/evanbrobertson/neo-grep/commit/51cbc12028331aaa3b3a17dd5342a7cf453de3a4))
* **site:** update the hero and drop copy, drop the section eyebrows ([dff056a](https://github.com/evanbrobertson/neo-grep/commit/dff056aae9973daab61751f0e7531e89ed0cd981))
* **xtask:** add the differential oracle suite against rg 16.0.0 ([fff6347](https://github.com/evanbrobertson/neo-grep/commit/fff63477b153a7f170da3f15cf712334e66ad3cd))
* **xtask:** allow unsafe in one leaf crate, neog_sys, and check it stays contained ([25f4f6d](https://github.com/evanbrobertson/neo-grep/commit/25f4f6d646fb9d66cb85897ceb1101bc2db4cce3))
* **xtask:** build-pgo takes --target for any target that runs on the host ([f418fc9](https://github.com/evanbrobertson/neo-grep/commit/f418fc9a28e19acebdd63bc5ad7f14c707620966))


### Bug Fixes

* **ci:** run setup-rust on macOS runners, which have no timeout command ([f4b9d01](https://github.com/evanbrobertson/neo-grep/commit/f4b9d01989cb2877e742fbe5c92690e9a0869afb))
* **external:** end a child's pipe the way rg does, so an early stop reports the same error ([881aefb](https://github.com/evanbrobertson/neo-grep/commit/881aefb29400dc2156184b887243d5c658b4af64))
* **neog:** bound the work of the in-process zstd decoder, not only its output ([56fc773](https://github.com/evanbrobertson/neo-grep/commit/56fc773fe1cb1b11ce317c65597085097b6cefd2))
* **neog:** report a stdout write error once and name the first file of the failed batch ([5272ec2](https://github.com/evanbrobertson/neo-grep/commit/5272ec260b951701366d2aaff97fd9054f858459))
* **neog:** send a FIFO or device named .zst or .gz to the decompressor without opening it ([350c897](https://github.com/evanbrobertson/neo-grep/commit/350c89721e9244d00dd60bcdd765def9ea3477a3))
* **neog:** wait for a decompressor or --pre child after a search quit early ([b18e659](https://github.com/evanbrobertson/neo-grep/commit/b18e65948c125feb9de3a4e1056b253bfd4e515e))
* **neog:** write a batch of small files' output after at most 10 ms ([63d8c0f](https://github.com/evanbrobertson/neo-grep/commit/63d8c0fb9fbc9b02c890c741455d96f59576b900))
* **printer,flags,neog:** --crlf, -U -r/-o blocks, -c -v -o, --json -r captures, -q --stats ([5f2ec32](https://github.com/evanbrobertson/neo-grep/commit/5f2ec3212bf6692e470d8119e7b1fae1e64a1333))
* **regex:** decide a word boundary at the start of a line from the line alone ([49d38ee](https://github.com/evanbrobertson/neo-grep/commit/49d38ee1beea22c519b41c2ee5cb766a320bbc5b))
* **search,printer,neog:** close the last 8 oracle cases against rg 16.0.0 ([dc10d16](https://github.com/evanbrobertson/neo-grep/commit/dc10d1670fbd56baf0d553cbf9c2d3088020c391))
* **search,printer:** match rg on -U -r neighbours, -z -U, empty EOF counts, -U -A and -v -m with \z ([241e3e3](https://github.com/evanbrobertson/neo-grep/commit/241e3e37728345b6635b092c7773f96b373d5674))
* **search:** bound what one chunk of a split file writes and how much the stager may hold ([6627d0a](https://github.com/evanbrobertson/neo-grep/commit/6627d0a10e4485cb27db6007805057f211e03a14))
* **search:** keep every read-ahead buffer in the exchange; tune helpers ([5814341](https://github.com/evanbrobertson/neo-grep/commit/581434141f7d9f20194b678c8fa0c647f3e4fe6d))
* **search:** match rg on -U -r captures, count-matches, -z first fill, -m context and read-ahead errors ([a9f6d5a](https://github.com/evanbrobertson/neo-grep/commit/a9f6d5ab5d9615acb0d95a4d3e60365fbaa1e266))
* **search:** read as far as rg does after a long line, and stop -v where rg does after a NUL ([224a8d1](https://github.com/evanbrobertson/neo-grep/commit/224a8d1953d0ff3bd0ab4c983d46fa3a4b710516))
* **site:** derive app.js figures from data.js and fail CI on literals ([a7504cf](https://github.com/evanbrobertson/neo-grep/commit/a7504cf54936385532a7d076f2879d50ebcf8657))
* **site:** shorten the footer sign to NEON SYSTEMS // THE FUTURE IS NEON ([4d4fbf3](https://github.com/evanbrobertson/neo-grep/commit/4d4fbf32b2aa52c56d36bb65bdd03176d065cb06))
* **walk,flags,neog:** match the oracle's walk order, messages, and exit status ([fc1bf9a](https://github.com/evanbrobertson/neo-grep/commit/fc1bf9a0c2dad3f628bc28cd827dbee19925b8b8))
* **xtask:** keep a corpus whose stamp is current, and drop the case count from the CI job name ([79f964c](https://github.com/evanbrobertson/neo-grep/commit/79f964c1bae851b1ca0486e8eed0a4d95f0f8652))
* **xtask:** train PGO on the -j1 sequential path and allow feature builds ([9b21ef2](https://github.com/evanbrobertson/neo-grep/commit/9b21ef2ac8f44a0b6c2c6ae97f33083f1d18e36c))
* **zip,uring,search,sort,ci:** close the ten review findings of drop 01.1 ([ec3d0c9](https://github.com/evanbrobertson/neo-grep/commit/ec3d0c963adc0f88e5dfd98e93c0d6113540d2ab))


### Performance Improvements

* **external:** decode small .zst files in process with ruzstd ([c923e92](https://github.com/evanbrobertson/neo-grep/commit/c923e920df5633602d663f99e8156bd40bf5e005))
* **ignore,regex:** box large ignore rule sets and the ascii-ci engine ([b5f9c79](https://github.com/evanbrobertson/neo-grep/commit/b5f9c79b539a4c03b189746d7a4d3caa7c615941))
* **ignore:** reject names no rule can match with one ending filter and a cheap name hash ([f5bf9b1](https://github.com/evanbrobertson/neo-grep/commit/f5bf9b122ae245352f1d009add42673dfd578a8d))
* **ignore:** skip the built-in type table when no type flags are set ([616bb2f](https://github.com/evanbrobertson/neo-grep/commit/616bb2fe6498c885433c286f604b2b9c0877cf95))
* **neog_uring:** read into plain buffers, not registered ones ([04f7336](https://github.com/evanbrobertson/neo-grep/commit/04f733600f1fc00cfc4b253b70e97a5e0b2d3b5f))
* **neog_walk:** use the ring only where a trial shows it pays ([551a243](https://github.com/evanbrobertson/neo-grep/commit/551a243a41e7a5823977717b88e98289fa8396eb))
* **neog:** batch the output of small files across files on piped parallel runs ([0ea7a28](https://github.com/evanbrobertson/neo-grep/commit/0ea7a2842697ec78d47827162e57981b38eb1a16))
* **neog:** build mimalloc with no_thp so worker startup stops zero-filling huge pages ([e2835c4](https://github.com/evanbrobertson/neo-grep/commit/e2835c47d5cba6514801cfa57c16a1db94c05a0b))
* **neog:** compile the search loops once for stdout and --sort workers ([8b7c27d](https://github.com/evanbrobertson/neo-grep/commit/8b7c27dbf498421481cc7fced22cbb9d579e7f81))
* **neog:** decode .gz and .zst in process for -z ([d653f4d](https://github.com/evanbrobertson/neo-grep/commit/d653f4da0c15d00c653befc9a174c18f9099f654))
* **neog:** keep a large file's output in memory instead of holding the stdout lock ([1fb655c](https://github.com/evanbrobertson/neo-grep/commit/1fb655c21fed64ee6b2b9bf541e6218655a6bb0e))
* **printer,regex,search:** plain-line printing, DFA thrash reset per file, line-hit fuzzing ([7f929dc](https://github.com/evanbrobertson/neo-grep/commit/7f929dc7c1ab3261e7bfb476809e74b44a08a018))
* **printer:** print plain path-prefixed lines without the general path ([907f3f6](https://github.com/evanbrobertson/neo-grep/commit/907f3f623783d8362f6d4fd4ae357da750a9fbd6))
* **regex,search:** read ahead large files, prefilter lines, skip span searches ([c5278c5](https://github.com/evanbrobertson/neo-grep/commit/c5278c59d6d78cd1c66a67021bdb4ff570f8aebd))
* **regex:** find a -w literal with memmem and two byte tests ([cce8b00](https://github.com/evanbrobertson/neo-grep/commit/cce8b00d3afb78b7bba10d3bad8d8af823bc970a))
* **regex:** prefilter on a run of one small byte class ([d4a7ddb](https://github.com/evanbrobertson/neo-grep/commit/d4a7ddb81579313f00e3104ca1877a3a047f60f1))
* **regex:** search a case-folding literal set with a vector Teddy ([d1b1bb8](https://github.com/evanbrobertson/neo-grep/commit/d1b1bb84a38b74bc63cd2d5a4fd9119786d808be))
* **regex:** skip a literal hit that follows a byte no match can have before it ([90f35d9](https://github.com/evanbrobertson/neo-grep/commit/90f35d9ca78644f35863c9d9de9ffda870561142))
* **search:** ask for one read window first when nothing reads the file ahead ([d077d60](https://github.com/evanbrobertson/neo-grep/commit/d077d609cbcec700a822d35d78409554251fcdfe))
* **search:** find only the line of a match for -l, -q and -c ([730b0d5](https://github.com/evanbrobertson/neo-grep/commit/730b0d5e63feaf71a2e71e6042e2372d9fed49b6))
* **search:** grow a long line's read buffer once, not by doubling ([09d4601](https://github.com/evanbrobertson/neo-grep/commit/09d460162b92cfa9771960fab263ba37609825c0))
* **search:** let the workers write the lines of a file whose output is large ([5394a3f](https://github.com/evanbrobertson/neo-grep/commit/5394a3f052e039677d940913c4ef2f0b7bd22100))
* **search:** quit on a NUL in a partial line without reading the rest of the file ([3e003e7](https://github.com/evanbrobertson/neo-grep/commit/3e003e7bd86e55b9c7ee296698c9557f6c794c43))
* **search:** read a few KiB past a chunk to find its last line, not a whole chunk ([6d8505c](https://github.com/evanbrobertson/neo-grep/commit/6d8505c905b4e0ef928528ca24559ca6122fd8b2))
* **search:** read ahead with helper threads only where cores are idle ([45850ad](https://github.com/evanbrobertson/neo-grep/commit/45850ad344a3caffa9a809f4236e3b0abdef5cae))
* **search:** search a literal in a file under 8 MiB in place ([8ef5565](https://github.com/evanbrobertson/neo-grep/commit/8ef556523f2dffba59a8450717ce6b302e34efa1))
* **search:** split a big file without timing the pattern first ([25c5291](https://github.com/evanbrobertson/neo-grep/commit/25c52919a75f2bc5c557a7eb03d8a2d88b7fd9c0))
* **search:** split a file in one pass, with the workers writing the lines ([1b2428a](https://github.com/evanbrobertson/neo-grep/commit/1b2428a067c9e80603b00722d46a2370d86aa7eb))
* **search:** split a file only when its search is costly ([f649591](https://github.com/evanbrobertson/neo-grep/commit/f649591ec0bb48fa8e1a53f47a9a73d70a822f8f))
* **search:** treat a -w literal like the other literal engines when deciding to split ([ff2bece](https://github.com/evanbrobertson/neo-grep/commit/ff2bece6c061fde6e8d7aee06158e4437a7de173))
* **search:** wire single-file threads, size the arena per mode, shrink hot types ([c96f207](https://github.com/evanbrobertson/neo-grep/commit/c96f207ccaa05f9df6ca8b00591222f230c974b8))
* **site:** load the cursor files only for a fine pointer with hover ([8715b91](https://github.com/evanbrobertson/neo-grep/commit/8715b919b1356eeea69d5d7dcf2cccdab40d421a))
* **site:** score 100 in Lighthouse on mobile and desktop, and fit a phone ([55afa32](https://github.com/evanbrobertson/neo-grep/commit/55afa32570a3d7feb75a27a05eb9b313fe7a4c1b))
* **walk,neog:** search --sort on every core and fan flat directories out ([9243a98](https://github.com/evanbrobertson/neo-grep/commit/9243a9861a116003077d8086455967b79bfbaf87))
* **zstd:** decode .zst in process with libzstd, up to 2 MiB ([29a1a0c](https://github.com/evanbrobertson/neo-grep/commit/29a1a0cec3aa54a271b79ea825e8e606a80e9ff3))


### Miscellaneous Chores

* release 0.1.0 ([6ba9acf](https://github.com/evanbrobertson/neo-grep/commit/6ba9acf769cbb869a9e6eac0d53389367c75e579))
