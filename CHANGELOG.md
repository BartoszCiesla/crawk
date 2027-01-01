# Changelog

## [Unreleased]

## [0.8.0](https://github.com/BartoszCiesla/crawk/compare/v0.7.1...v0.8.0)

### ⛰️ Features


- *(analyzer)* Name the crate root when it is not a directory - ([b811453](https://github.com/BartoszCiesla/crawk/commit/b811453d3fa4219df56bcec0f395926e24bc512c))

### 🐛 Bug Fixes


- *(analyzer)* [**breaking**] Look for the check config in the package root - ([61f9fca](https://github.com/BartoszCiesla/crawk/commit/61f9fca7c00165c78c042f793337cc0ac85dd5d9))
- *(analyzer)* Fail when a target cannot be analysed - ([0cda1de](https://github.com/BartoszCiesla/crawk/commit/0cda1de4d9ec60cb8cb5dc1f38680ef3a243a9bb))
- *(analyzer)* Log a module's reference count, not the modules so far - ([881716d](https://github.com/BartoszCiesla/crawk/commit/881716dedcfbc64e45834ec99ad6113d209cbe23))
- *(analyzer)* Read a test file's inline module, not the whole file - ([dc09f78](https://github.com/BartoszCiesla/crawk/commit/dc09f78eddb0f5d80ba815a72c731e5cec89863a))
- *(analyzer)* Give a module named lib its own node - ([b744f94](https://github.com/BartoszCiesla/crawk/commit/b744f944bb627f1d00257cc236844311cfb6962a))
- *(analyzer)* Read a root alias once - ([9230973](https://github.com/BartoszCiesla/crawk/commit/92309732f59f3bc553c31ef18252437e5e8dcec8))
- *(analyzer)* Name integration test roots like binaries - ([dce8a1b](https://github.com/BartoszCiesla/crawk/commit/dce8a1be64614cb67f7bd19b9ad1b35e54ca6b49))
- *(analyzer)* Discover binaries from their cargo entry point - ([157837b](https://github.com/BartoszCiesla/crawk/commit/157837b58182598ac9ad17fbf49bdd97e5bda460))
- *(analyzer)* Honour a non-recursive use of a test module - ([4fb8549](https://github.com/BartoszCiesla/crawk/commit/4fb8549bf8fa4f07edca4fa44a6907b83075f374))
- *(analyzer)* Address a test target by its root name - ([44247d6](https://github.com/BartoszCiesla/crawk/commit/44247d6518d2dafc97b749247324d56b050a7a1a))
- *(analyzer)* Take target roots from cargo metadata - ([531975e](https://github.com/BartoszCiesla/crawk/commit/531975e1e80fab73d178642dc175465cab81b8bb))
- *(build)* Declare the real MSRV and verify it in CI - ([98a8968](https://github.com/BartoszCiesla/crawk/commit/98a896847397ffd1dbd603260b4c406aba49abf8))
- *(check)* Create the --init config atomically - ([50664bc](https://github.com/BartoszCiesla/crawk/commit/50664bcb5d29e4ed404fc9c693efa5e3dc70c558))
- *(cli)* Drop long dependencies alias of deps - ([d1e8757](https://github.com/BartoszCiesla/crawk/commit/d1e875704fe14d9c7e968dd2f28bfb701fa9bff1))
- *(cli)* Name the module that list --depth hides - ([46b3e32](https://github.com/BartoszCiesla/crawk/commit/46b3e32dc4f44986c33647c96b97a992760b0869))
- *(cli)* Show private modules as private in list --visibility - ([fc8a5fe](https://github.com/BartoszCiesla/crawk/commit/fc8a5fe79970c6d2219f760b7e941ae89c11235b))
- *(cli)* Reject --show-apis with check --init - ([8264039](https://github.com/BartoszCiesla/crawk/commit/826403925d7c0806fb65c25556519719d1fd6c4d))
- *(cli)* Reject flags that deps --orphans ignored - ([adb0adf](https://github.com/BartoszCiesla/crawk/commit/adb0adfa94126b171902584c9ff888710d4965a4))
- *(cli)* Rename short of list --visibility to -i - ([59e741a](https://github.com/BartoszCiesla/crawk/commit/59e741a0ff8810cad59369895af35c6b6a1ed50e))
- *(cli)* Accept global options after the subcommand - ([ea311cc](https://github.com/BartoszCiesla/crawk/commit/ea311cc29894ad7d256b5346d3b31be8da988607))
- *(cli)* Rename deps --path to --route - ([436eb5c](https://github.com/BartoszCiesla/crawk/commit/436eb5c29532d7ebe07bdbf4df1a23a9f25c826e))
- *(cli)* Keep a single Z in the help build timestamp - ([ed143e3](https://github.com/BartoszCiesla/crawk/commit/ed143e30f7c68393603a9b91fa96af41b039f6b4))
- *(cli)* Announce every empty result on stderr - ([2a1d7e5](https://github.com/BartoszCiesla/crawk/commit/2a1d7e5bd2414843e34e879a4325cff477b3ef21))
- *(cli)* Exit cleanly when stdout or stderr is closed - ([3c13588](https://github.com/BartoszCiesla/crawk/commit/3c135884f6902457114b9a85f18036f0473c1b61))
- *(cli)* Keep warnings on stderr when logging to a file - ([97e23f4](https://github.com/BartoszCiesla/crawk/commit/97e23f4b123ec28f021291b7b15b8210d3c9c573))
- *(cli)* Spell every module-not-found error the same way - ([a7f9000](https://github.com/BartoszCiesla/crawk/commit/a7f9000437aa5c26ec5ed3182d540654599170cc))
- *(discover)* Merge cfg variants of one module - ([7cf7e90](https://github.com/BartoszCiesla/crawk/commit/7cf7e90aee34dedcf69a8990ee12cdab50ccd6a1))
- *(discover)* Report canonicalization failures as such - ([f45deca](https://github.com/BartoszCiesla/crawk/commit/f45deca2dd913ccaaab87fb4da7f7d240fbc1996))
- *(discover)* Look for a mod's file where rustc does - ([b7e80cb](https://github.com/BartoszCiesla/crawk/commit/b7e80cb644fb05dffe4368672e4501f9d32f6c10))
- *(discover)* Skip the entry file when probing its namesake - ([68bbf19](https://github.com/BartoszCiesla/crawk/commit/68bbf1932480a05eb40f2da70b48233454d5dbda))
- *(discover)* Name binaries and their modules by cargo target - ([eb1b4e2](https://github.com/BartoszCiesla/crawk/commit/eb1b4e2ce28f9a72b28a67c1f80c17e2b3c1b8dd))
- *(discover)* Split scope by a target entry point's own declarations - ([43f29bb](https://github.com/BartoszCiesla/crawk/commit/43f29bb91384433639703987df23544f2f4fae5a))
- *(discover)* Export CrateInfoError from the library root - ([5fe3c5e](https://github.com/BartoszCiesla/crawk/commit/5fe3c5eed43c9d01c0758fc7b6224e1fd9d06d96))
- *(discover)* Treat a library of any crate type as the library - ([d0fa938](https://github.com/BartoszCiesla/crawk/commit/d0fa93885318b73df4f568a2bb4102f4db39b2aa))
- *(model)* Count references in AnalysisResult len and is_empty - ([3ed94d4](https://github.com/BartoszCiesla/crawk/commit/3ed94d4791fde754dcd8906f2046db101cb07613))
- *(parser)* Stop reading crate names as own modules - ([62300fa](https://github.com/BartoszCiesla/crawk/commit/62300fad6a06df58935d6e1393e337e2c4613fd1))
- *(parser)* Record use items that start with braces - ([688c16e](https://github.com/BartoszCiesla/crawk/commit/688c16ebb8673269c51244c95bbd2956646bbc53))
- *(parser)* Resolve imported names in every path - ([47d0e1f](https://github.com/BartoszCiesla/crawk/commit/47d0e1f355e4a0dfddda3c871fbd95e8cf2e0ad6))
- *(parser)* Stop crediting a target root with its inline modules - ([e3847b9](https://github.com/BartoszCiesla/crawk/commit/e3847b91388baafcc1abcb954ff0d7ac81a10675))
- *(parser)* Ignore a lone name spelled like a child module - ([1f7f898](https://github.com/BartoszCiesla/crawk/commit/1f7f89833db686a0746f0fa371d116b43741358f))
- *(parser)* Recognise crate-name paths outside use items - ([8f8d654](https://github.com/BartoszCiesla/crawk/commit/8f8d654a18edfa0be00c09baf821384e88685709))
- *(resolve)* Expand a glob in a test from the test, not the library - ([98bedb6](https://github.com/BartoszCiesla/crawk/commit/98bedb65a08da3242c5d7c8461e60d94555104b9))

### 🚜 Refactor


- *(analyzer)* Stop deriving Clone for Analyzer - ([e5e0fd0](https://github.com/BartoszCiesla/crawk/commit/e5e0fd0cf17f0961e65aa49f2c9bb277a9688828))
- *(cache)* Read and parse source files through one helper - ([8e97cf5](https://github.com/BartoszCiesla/crawk/commit/8e97cf582fa093e22d45913743059364e715a64f))
- *(cli)* Take --format names from ValueEnum, drop Display impls - ([170d62c](https://github.com/BartoszCiesla/crawk/commit/170d62ca479875516c6563565effa0e5a1b76768))
- *(discover)* Resolve a test's modules under its test@ root - ([de019d4](https://github.com/BartoszCiesla/crawk/commit/de019d4acf6ec02dd114a72a92893a9a5c9423ab))
- *(discover)* Drop unreachable empty-split guards - ([4d5cafe](https://github.com/BartoszCiesla/crawk/commit/4d5cafed5523c2f5fa389c6056a5111300819e69))
- *(parser)* Return references instead of storing them - ([36c17a5](https://github.com/BartoszCiesla/crawk/commit/36c17a5a27ff2f0a4e591eb38a95e3550eb4ddad))
- *(parser)* Resolve bare paths in the visitor - ([40dbb17](https://github.com/BartoszCiesla/crawk/commit/40dbb17039d224c32c021d0f5c1da7c064face11))
- Clean up minor idiom nits - ([96b0dfa](https://github.com/BartoszCiesla/crawk/commit/96b0dfab7500feb7fff96a96044e923df676ff33))
- Remove panicking map lookups - ([bb80add](https://github.com/BartoszCiesla/crawk/commit/bb80addd8569022d20e4232f7ea4c5a1cf8f3a58))

### 📚 Documentation


- *(cli)* Align list --depth help with use and deps - ([53557cd](https://github.com/BartoszCiesla/crawk/commit/53557cde76b84fca0a17fc2a5f7b4437ca5a8c3f))
- *(cli)* Fix highlight example and describe --init with --config - ([2093de0](https://github.com/BartoszCiesla/crawk/commit/2093de0a1ec25e16ceaa003ba7cfb083a9583904))
- *(cli)* Unify option summaries and value names - ([1b18ee4](https://github.com/BartoszCiesla/crawk/commit/1b18ee4a074cad83c8596272a5c3d6b9f481e050))
- *(cli)* Explain why validate_module_path accepts hyphens - ([ee37f36](https://github.com/BartoszCiesla/crawk/commit/ee37f361efc48c760cbe99bda53548f55289608c))
- *(cli)* Document restrict rules in check help - ([9ab1c16](https://github.com/BartoszCiesla/crawk/commit/9ab1c1693f4a69e9783ae9a9dafcaca66edfe90f))
- *(error)* Correct what ModuleAnalysisFailed reports - ([78ac984](https://github.com/BartoszCiesla/crawk/commit/78ac984b5a3dc276352cae0207b01e3042f1ccfb))
- Name integration test roots as valid use targets - ([b8bbff5](https://github.com/BartoszCiesla/crawk/commit/b8bbff5964b129ffc184f054bb19b6e11b8b9455))
- Enforce missing_docs and document remaining gaps - ([0be305c](https://github.com/BartoszCiesla/crawk/commit/0be305c7b4c53843c7d98e4d5e53d62217771997))

### ⚙️ Miscellaneous Tasks


- Bump Rust toolchain, CI actions and dependencies - ([79cf043](https://github.com/BartoszCiesla/crawk/commit/79cf043098dcbb5c6ed4ceb21b8137346e50e9fb))
- Adapt hooks to cargo-sort 2.1.5 and zizmor 1.33.1 - ([c00c9f7](https://github.com/BartoszCiesla/crawk/commit/c00c9f730dd407d086a879d9a8e9f1982b544930))
- Bump CI actions and crate dependencies - ([65907ac](https://github.com/BartoszCiesla/crawk/commit/65907ac5c32b45bc0a95cecea9cb192d0d59c476))
- Always check deny advisories and run them daily - ([fe35c80](https://github.com/BartoszCiesla/crawk/commit/fe35c80d5f51debf82d6055267b98e5cddf733e6))
- Bump toolchain, CI actions and crate dependencies - ([843173d](https://github.com/BartoszCiesla/crawk/commit/843173d717fe5ed23b139b734d4648e77e150b16))
- Bump CI actions, const_format and libz-sys - ([e7d7a9f](https://github.com/BartoszCiesla/crawk/commit/e7d7a9ff53e5279b82adb168b01bff1d173cec6e))


## [0.7.1](https://github.com/BartoszCiesla/crawk/compare/v0.7.0...v0.7.1)

### 🐛 Bug Fixes


- *(build)* Set git describe when building without a repository - ([31500c6](https://github.com/BartoszCiesla/crawk/commit/31500c6f2b68387a755786b3adad46d917db118a))
- *(discover)* Match library paths by crate name, not package name - ([6125101](https://github.com/BartoszCiesla/crawk/commit/6125101837d06ee1a72fcdc6ac513ef0f9b9200f))
- *(discover)* Select the root package by id, not by name - ([314fdef](https://github.com/BartoszCiesla/crawk/commit/314fdef848c5c8fe3d1b74474ea3a794c5df7974))

### 🚜 Refactor


- Tell crate name and package name apart in identifiers - ([612f0c4](https://github.com/BartoszCiesla/crawk/commit/612f0c4a199d2c22331b507e76b10b1af99ca770))

### ⚙️ Miscellaneous Tasks


- Bump CI actions and crate dependencies - ([2dc2362](https://github.com/BartoszCiesla/crawk/commit/2dc236266bd3a1eb193b21eb56cded8c06c45f71))
- Scope fixture/check build hook and cover bin_only, workspace - ([b5f4664](https://github.com/BartoszCiesla/crawk/commit/b5f4664591d68d29fd4757602a0cc2e74ca90e84))
- Refresh crate description and keywords - ([0b4ac55](https://github.com/BartoszCiesla/crawk/commit/0b4ac55df501d41db85ea65378c9212bbf421ae5))


## [0.7.0](https://github.com/BartoszCiesla/crawk/compare/v0.6.0...v0.7.0)

### ⛰️ Features


- *(check)* Freeze existing cycles in --init scaffold - ([3b06e6d](https://github.com/BartoszCiesla/crawk/commit/3b06e6dfcc19e13c62892efcbdd9114c5a8586c2))
- *(check)* Add deny rules for bin/lib layer boundaries - ([fd64e80](https://github.com/BartoszCiesla/crawk/commit/fd64e80b38da9f9bf626dfbf929e0cd7f3783a78))
- *(check)* Improve --init output with clearer instructions - ([f0ef2a2](https://github.com/BartoszCiesla/crawk/commit/f0ef2a20ff0430d5bd61ef7079cd310e95f7f028))
- *(check)* Support per-group deny-same-layer policy - ([ef52d53](https://github.com/BartoszCiesla/crawk/commit/ef52d53c2bdc20b7cc123857374a33d5303a4b4a))
- *(check)* Allow overlapping layer groups - ([bae5df3](https://github.com/BartoszCiesla/crawk/commit/bae5df3d07b90e226c791dd8a05e7e260d513c70))
- *(check)* Add --init flag to scaffold starter config - ([4bfa09b](https://github.com/BartoszCiesla/crawk/commit/4bfa09b0ce4873a530303ad91fbe6a4d42a867e8))
- *(check)* Add architectural linting command - ([942ee26](https://github.com/BartoszCiesla/crawk/commit/942ee2614df647b7b0074dbbf57df27aef414191))
- *(rules)* Add restrict rule for allowed dependency targets - ([bc6ea8e](https://github.com/BartoszCiesla/crawk/commit/bc6ea8e6172e00fcfeb5d874cba8ff967da9b359))
- *(rules)* Add deny-cycles rule with cycle allowlist - ([30cb577](https://github.com/BartoszCiesla/crawk/commit/30cb577b55d89059b1dee074dbc6c608614e1fef))
- *(rules)* Add deny rule to check command - ([5fd8eb0](https://github.com/BartoszCiesla/crawk/commit/5fd8eb031d166280089407f118a1eb17dcc0de3c))

### 🐛 Bug Fixes


- *(analyzer)* Surface real errors from non-recursive discovery - ([42eac58](https://github.com/BartoszCiesla/crawk/commit/42eac58a351e849193f5d91525416b93ce23ede2))
- *(analyzer)* Make why resolve refs via shared deps resolver - ([2169e30](https://github.com/BartoszCiesla/crawk/commit/2169e30490d0708cab69173decafa0af6a5434ce))
- *(cli)* Correct valid binary root names in use help - ([82031be](https://github.com/BartoszCiesla/crawk/commit/82031be04ca7002c6e1049612348ef7ed2ac6c4b))
- *(cli)* Reject single-colon module path separators - ([ee6813d](https://github.com/BartoszCiesla/crawk/commit/ee6813d6550197d9020551280abc03ca22666c6a))
- *(cli)* Keep deps --path lookup at full module granularity - ([8ceb367](https://github.com/BartoszCiesla/crawk/commit/8ceb3670092df3e1992953cee8735ea9eb54a2b8))
- *(cli)* Map pre-dispatch check errors to exit code 2 - ([a568474](https://github.com/BartoszCiesla/crawk/commit/a568474aba30e7c86e0627cd24f9df715355573d))
- *(discover)* Peel inline-scope prefixes shortest-first - ([d268475](https://github.com/BartoszCiesla/crawk/commit/d26847546f50c4faf453f2ae47ac18de112b2ccc))
- *(discover)* Enforce file-size limit on the discovery read path - ([d4c1d38](https://github.com/BartoszCiesla/crawk/commit/d4c1d386bea2bd62d7ec928002ecec82eb580b9b))
- *(discover)* Resolve external test module in shallow -t collection - ([e417d2a](https://github.com/BartoszCiesla/crawk/commit/e417d2a5c6d3b58d4d6a50e9096a652d2cd66ed5))
- *(discover)* Detect target entry points via cargo metadata - ([95a2eaf](https://github.com/BartoszCiesla/crawk/commit/95a2eafec8a1c1790987bbd0af00f50256073191))
- *(discover)* Resolve file-based mod nested inside inline module - ([dc86d30](https://github.com/BartoszCiesla/crawk/commit/dc86d30a7ef0e3657f59ba686e22b18938dd9daa))
- *(graph)* Fall back to lib for unresolved crate-root refs - ([22113f3](https://github.com/BartoszCiesla/crawk/commit/22113f3bece47a62a877823cf411e93c81a13832))
- *(logger)* Gate ANSI colors on TTY detection and NO_COLOR - ([20a02d0](https://github.com/BartoszCiesla/crawk/commit/20a02d0208fa363e183e5c705e66476723419db7))
- *(logger)* Route console tracing logs to stderr - ([6a893da](https://github.com/BartoszCiesla/crawk/commit/6a893daa3ac1767f0244044914f2b0906b547f77))
- *(parser)* Error on unresolved inline scope instead of silent empty - ([0562752](https://github.com/BartoszCiesla/crawk/commit/0562752d346bc386d4a28afaa0f05b69fb578f4c))
- *(parser)* Visit qself type path only once - ([f4c1847](https://github.com/BartoszCiesla/crawk/commit/f4c184752ba8f816a41e6fb76346789e3fb1a9f1))
- *(parser)* Verify second colon before consuming in token scan - ([2d90152](https://github.com/BartoszCiesla/crawk/commit/2d901527afd334e332c878e9f97df0d2d09c018c))
- *(parser)* Skip child submodules when analyzing a filtered module - ([c98cc9f](https://github.com/BartoszCiesla/crawk/commit/c98cc9ff30a3c8d5b5bd5e845e04f09b686b163a))
- *(parser)* Resolve bare crate-root sibling paths in test modules - ([c433274](https://github.com/BartoszCiesla/crawk/commit/c4332748f265b73caccd2f20d0fd13a0833d5f52))
- *(reference)* Avoid double colon in crate-root glob rendering - ([c7df3ec](https://github.com/BartoszCiesla/crawk/commit/c7df3ec9d112b533aaf20c3080994c26698b4c72))
- *(resolve)* Detect inline glob path shortest-first - ([9abe734](https://github.com/BartoszCiesla/crawk/commit/9abe7346f6dc5d9e3a3ac76ab92672cfff3372cd))
- *(resolve)* Strip crate name from package-name glob visibility target - ([d7d2332](https://github.com/BartoszCiesla/crawk/commit/d7d233257981dd1f7126402dc938a40547a86231))
- *(rules)* Exempt parent-submodule edges from deny-same-layer - ([008f3c3](https://github.com/BartoszCiesla/crawk/commit/008f3c3c0acec56d494d3e3896b20908651665c5))

### 🚜 Refactor


- *(graph)* Move path truncation out of the binary into lib - ([a69f1ba](https://github.com/BartoszCiesla/crawk/commit/a69f1ba4fcb915ff3fdefff0492885e1710a641a))
- *(module_path)* Unify subtree and parent-path predicates - ([2578161](https://github.com/BartoszCiesla/crawk/commit/25781611a9de91be1db6e30ae8c639c2bb0333f0))
- *(parser)* Unify path-prefix parsing in one splitter - ([e301bc9](https://github.com/BartoszCiesla/crawk/commit/e301bc93d88ba57e0f186b92e1d5623fb9c3f51d))
- Reduce complexity - ([75d536c](https://github.com/BartoszCiesla/crawk/commit/75d536c0537514f583b3f24f01c942732debf635))

### 📚 Documentation


- *(check)* Document deny rules and --init output - ([cd489f4](https://github.com/BartoszCiesla/crawk/commit/cd489f4f103929b94578a4204dff9e360c889444))
- Document dependency model and blind spots - ([8ca135b](https://github.com/BartoszCiesla/crawk/commit/8ca135bf8d73e7a36bbb25c07d5cce7813f4bad8))
- Document restrict rules - ([b51077d](https://github.com/BartoszCiesla/crawk/commit/b51077dad380efa8f2f1dd0f61d96e75fab82c59))
- Document deny-cycles and the cycle allowlist - ([e75da03](https://github.com/BartoszCiesla/crawk/commit/e75da03e8e7bc60784ce85f6870791dfc2aeaef9))
- Mention architectural checks in feature list - ([dc46fef](https://github.com/BartoszCiesla/crawk/commit/dc46fef53afa4cd3c58169ee1aeb03a356850cdf))
- Fix intra-doc link syntax in rustdoc comments - ([50acc12](https://github.com/BartoszCiesla/crawk/commit/50acc1276b732415502bc8749634f76f6d4bf30b))

### ⚡ Performance


- *(discover)* Memoize module resolution and root canonical path - ([8e94af4](https://github.com/BartoszCiesla/crawk/commit/8e94af438d528fd9429d93c723cf23b629fcc1b9))
- *(discover)* Cache root package index to avoid per-call scan - ([8ca9b12](https://github.com/BartoszCiesla/crawk/commit/8ca9b12a4feb5243fb567ddad17e1370b98ba34f))
- *(discover)* Thread ParseCache through inline module resolution - ([4d12591](https://github.com/BartoszCiesla/crawk/commit/4d125918948ae1bed70aa12e5e5f34fcf0ecf038))
- *(model)* Cache sort keys via sort_by_cached_key - ([39fc9a1](https://github.com/BartoszCiesla/crawk/commit/39fc9a1996be13a346f02932ea087cb105e21da6))
- *(parser)* Move refs out of visitor instead of cloning - ([ca6724e](https://github.com/BartoszCiesla/crawk/commit/ca6724ec3c9cb0b6a7e614fe0865d458c14c0f85))
- *(parser)* Return borrowed refs from parse_file - ([1df782a](https://github.com/BartoszCiesla/crawk/commit/1df782a7075d52a43a39e177b26892733572e3b8))
- *(reference)* Preallocate to_path_string buffer - ([3837bb0](https://github.com/BartoszCiesla/crawk/commit/3837bb0b0c06a6de13421fbafceb43a4cd287da7))

### 🧪 Testing


- *(check)* Cover deny-cycles and allow-cycle end-to-end - ([a455d85](https://github.com/BartoszCiesla/crawk/commit/a455d854290b03b4690bdf20d6a4e00d855e371f))
- *(cli)* Assert Display matches ValueEnum for output formats - ([c65eafe](https://github.com/BartoszCiesla/crawk/commit/c65eafe9bd9df3ec6778313f7f024005ca81df9a))

### ⚙️ Miscellaneous Tasks


- *(check)* Tighten bin-side contract with restrict rules - ([3ece5ff](https://github.com/BartoszCiesla/crawk/commit/3ece5ff3d82eb1ed60d26d033d99a96db2914e1c))
- *(lints)* Add clippy restriction lints and fix violations - ([a002a8d](https://github.com/BartoszCiesla/crawk/commit/a002a8d28c26bfc16bb7c2dccb46c503a5c39e0a))
- *(toolchain)* Bump Rust toolchain to 1.96.1 - ([e1cbbfb](https://github.com/BartoszCiesla/crawk/commit/e1cbbfb093bf09dec8283b277818c90cb12e3a38))
- Bump toolchain and CI action versions - ([23538f6](https://github.com/BartoszCiesla/crawk/commit/23538f6078d413bbf979780a24b2c52257e308bf))
- Fix toolchain-flake-lock-sync hook in CI replay - ([d9698b4](https://github.com/BartoszCiesla/crawk/commit/d9698b4d3b4fe1355810adc45a0e90d8b957dd0f))
- Verify nix flake resolves and builds - ([f006bdd](https://github.com/BartoszCiesla/crawk/commit/f006bdd32993ad2a7fbbb8a0b40b438c1a712bc8))
- Add crawk check as pre-push architectural gate - ([5513ddc](https://github.com/BartoszCiesla/crawk/commit/5513ddc002e5bb46ac5ecb1be81256a4e7f3d650))

### Build


- *(deps)* Bump syn to 3.0 and sync toolchain/flake - ([324e9c8](https://github.com/BartoszCiesla/crawk/commit/324e9c8614b9d9f6d90b6db45841f00d814a9dd4))


## [0.6.0](https://github.com/BartoszCiesla/crawk/compare/v0.5.2...v0.6.0)

### ⛰️ Features


- *(cli)* Add --path flag to deps command - ([79020cc](https://github.com/BartoszCiesla/crawk/commit/79020cce9870892e8ddf2ce45cb9ea1c1f2aec78))
- *(deps)* Add path renderers and wire --path dispatch - ([7834355](https://github.com/BartoszCiesla/crawk/commit/7834355f2f7693e9f2552af53b9cf63d8b1f13fe))
- *(graph)* Add shortest_paths BFS algorithm - ([cdf86a5](https://github.com/BartoszCiesla/crawk/commit/cdf86a559b6f9bcb8feb8fd3df006d4eebf78a52))

### 🐛 Bug Fixes


- *(analyzer)* Scope collect_references to current target's modules - ([b1f0b04](https://github.com/BartoszCiesla/crawk/commit/b1f0b044361298625b06e0c760ef027a8e55292e))

### 🚜 Refactor


- *(graph)* Return ShortestPaths from compute_shortest_paths - ([6f521ed](https://github.com/BartoszCiesla/crawk/commit/6f521ed7dcd347f24b6081207e8379a111982a17))

### 📚 Documentation


- *(readme)* Add codecov coverage badge - ([6fd1ad1](https://github.com/BartoszCiesla/crawk/commit/6fd1ad1f37486859ac9240daec25f3877dfad8eb))
- Document --path in README and CLI help - ([130ed38](https://github.com/BartoszCiesla/crawk/commit/130ed385ec76be95ba4b38877d5f5f5fd42ac336))

### 🧪 Testing


- *(deps)* Add paths fixture and integration tests for --path - ([e8f8af3](https://github.com/BartoszCiesla/crawk/commit/e8f8af34a78275ab1797de24222389d7c4048b62))

### ⚙️ Miscellaneous Tasks


- *(coverage)* Add codecov upload workflow - ([c32b232](https://github.com/BartoszCiesla/crawk/commit/c32b232b1581e8bf143e93b5f5aa9c44451591b3))

### Build


- Add profiling Cargo profile with debug symbols - ([d2be7e6](https://github.com/BartoszCiesla/crawk/commit/d2be7e68c98babfa144965c99082f0f824f68801))


## [0.5.2](https://github.com/BartoszCiesla/crawk/compare/v0.5.1...v0.5.2)

### ⚙️ Miscellaneous Tasks


- *(release)* Merge binary build into release workflow - ([0a0108b](https://github.com/BartoszCiesla/crawk/commit/0a0108b23166dada9e5219ae8b81a76b0722e801))


## [0.5.1](https://github.com/BartoszCiesla/crawk/compare/v0.5.0...v0.5.1)

### ⚙️ Miscellaneous Tasks


- *(release)* Publish draft releases after binaries build - ([8125f9d](https://github.com/BartoszCiesla/crawk/commit/8125f9d13c45bd845a378f7574cdb552d3d08c9d))


## [0.5.0](https://github.com/BartoszCiesla/crawk/compare/v0.4.2...v0.5.0)

### ⛰️ Features


- *(cli)* Add why command to explain module dependencies - ([0b6fa7f](https://github.com/BartoszCiesla/crawk/commit/0b6fa7f6890186ac513eb704073b2e436b0635cf))

### 🚜 Refactor


- *(build)* Move build script to standard location - ([8e7df80](https://github.com/BartoszCiesla/crawk/commit/8e7df80b9797ad4e146a7c524b9e26de84edfa15))
- *(format)* Extract shared format_api_suffix helper - ([6a3b69d](https://github.com/BartoszCiesla/crawk/commit/6a3b69d2d960a74b17a60ca25ac0c01eb11133dd))
- *(parser)* Extract complexity from process_use_tree - ([bdc113b](https://github.com/BartoszCiesla/crawk/commit/bdc113b5dca6bba6974c57a724520e1dd27d753d))

### 📚 Documentation


- *(readme)* Improve consistency and clarity - ([af71ce1](https://github.com/BartoszCiesla/crawk/commit/af71ce1f266cdeac51f8dc1f1e797800a585615f))
- *(readme)* Add documentation for why subcommand - ([d58d078](https://github.com/BartoszCiesla/crawk/commit/d58d07851e27135f0f8f5f78844fb7e54bf2b6ea))

### 🧪 Testing


- Add bin_only fixture and improve bin-only crates testing - ([fe36656](https://github.com/BartoszCiesla/crawk/commit/fe3665677141700c30c2357bbfd067b8dfda8aed))

### ⚙️ Miscellaneous Tasks


- *(build)* Bump MSRV to 1.88.0 and adopt let-chains - ([726aa76](https://github.com/BartoszCiesla/crawk/commit/726aa768da2be6175822d68af17e622a8a48e181))
- *(dev)* Add cargo-crap for code complexity tracking - ([03c897b](https://github.com/BartoszCiesla/crawk/commit/03c897b2a4a12e0d99ac538de929352a5e8faa81))
- *(toolchain)* Bump Rust toolchain to 1.96.0 - ([54cdad7](https://github.com/BartoszCiesla/crawk/commit/54cdad75b6c9b8fad2c4a4f26245b47b4620ce01))


## [0.4.2](https://github.com/BartoszCiesla/crawk/compare/v0.4.1...v0.4.2)

### 🐛 Bug Fixes


- *(build)* Use CRAWK_BUILD_USER instead of SysinfoBuilder - ([cacd0b9](https://github.com/BartoszCiesla/crawk/commit/cacd0b9c70dc5454abe50af20845b4413d239183))


## [0.4.1](https://github.com/BartoszCiesla/crawk/compare/v0.4.0...v0.4.1)

### 🐛 Bug Fixes


- *(build)* Override sysinfo user in release binaries - ([0133f5f](https://github.com/BartoszCiesla/crawk/commit/0133f5fbc4a8517b55533168d4a8e6a4d64ebb5a))


## [0.4.0](https://github.com/BartoszCiesla/crawk/compare/v0.3.0...v0.4.0)

### ⛰️ Features


- *(analyzer)* Recognize bare child module paths in use statements - ([bcb5e31](https://github.com/BartoszCiesla/crawk/commit/bcb5e319e110da683e065b1f086824f182df4611))
- *(build)* Add Nix flake for reproducible builds - ([553398b](https://github.com/BartoszCiesla/crawk/commit/553398b3bdcb6fa0a839a75fac7dc3283df2ffdf))
- *(cli)* Add --orphans flag to deps command - ([a03bbc0](https://github.com/BartoszCiesla/crawk/commit/a03bbc03430a97dddb328f6149d1b5a814e74deb))
- *(cli)* Add --cycles flag to deps command - ([812054e](https://github.com/BartoszCiesla/crawk/commit/812054e38adf0621bcf4b1d329c849b933d33691))
- *(cli)* Add --show-apis flag to deps command - ([a5e7c5c](https://github.com/BartoszCiesla/crawk/commit/a5e7c5c32a49dc607ed5850ba605c7f029f91a30))
- *(cli)* Add --format dot output for deps command - ([69a3f6e](https://github.com/BartoszCiesla/crawk/commit/69a3f6e148503b86f0163a0b766f630a8afa9810))
- *(cli)* Add --format grouped output for deps command - ([b922004](https://github.com/BartoszCiesla/crawk/commit/b9220045cb08bcdefbabaa2f53eec1e8d9454482))
- *(cli)* Add deps command to visualize inter-module dependencies - ([78ef298](https://github.com/BartoszCiesla/crawk/commit/78ef29899bc2a4cbfff24de691567665ed96fbb3))
- *(format)* Color API labels in DOT output - ([f76edb8](https://github.com/BartoszCiesla/crawk/commit/f76edb82a140972d0a4ef95ae7f0d96a7d7313f1))
- *(graph)* Add DependencyGraph and Analyzer::dependency_graph() - ([3802180](https://github.com/BartoszCiesla/crawk/commit/3802180f16adeca87943c06db77cfece1ecd19c1))
- *(graph)* Add graph module with types and analysis functions - ([1082994](https://github.com/BartoszCiesla/crawk/commit/108299496e65752b6c526065297b2a8908f51db2))
- *(parser)* Scan macro arguments and attributes for path references - ([a12c4be](https://github.com/BartoszCiesla/crawk/commit/a12c4be268548f8eab574024556a5a40ae906a98))
- *(parser)* Recognize bare child paths in expressions and types - ([9732875](https://github.com/BartoszCiesla/crawk/commit/97328753e984668acd6f5b4445ddac7aff6e13f8))

### 🐛 Bug Fixes


- *(analyzer)* Handle bare module paths from crate root (edition 2015) - ([6f37941](https://github.com/BartoszCiesla/crawk/commit/6f37941e21130bbaf8097d7780629cabd006dc26))
- *(parser)* Expand nested paths in grouped imports correctly - ([4b72895](https://github.com/BartoszCiesla/crawk/commit/4b728959b23a8c73aa23917c3c468b04d4e9de65))

### 🚜 Refactor


- *(format)* Add #[must_use] to pure formatting functions - ([cfea1fc](https://github.com/BartoszCiesla/crawk/commit/cfea1fc7b233d5cb48019dfa83f89aefd165d197))
- *(format)* Use lib graph types, simplify handle_deps_command - ([903ed4c](https://github.com/BartoszCiesla/crawk/commit/903ed4c3ebb3dbb02d772c118b5153e1d17ac20d))
- *(format)* Consolidate output formatters by command - ([3181986](https://github.com/BartoszCiesla/crawk/commit/3181986df32fed8cb82130bae2cd3862e8803c71))
- *(graph)* Narrow visibility of internal functions - ([61ebe3b](https://github.com/BartoszCiesla/crawk/commit/61ebe3b103800c2ea5c8c73bc2ce2316e460f91a))
- *(model,discover)* Accept impl Into<String> in constructors - ([90e824b](https://github.com/BartoszCiesla/crawk/commit/90e824b156d4e4ead6fcaa47ee47afd8e9a8584a))
- Improve code clarity and documentation - ([94f3e20](https://github.com/BartoszCiesla/crawk/commit/94f3e20c6379edcbf54fa035a011f759c7569120))

### 📚 Documentation


- *(discover)* Fix terminology in TargetKind doc comments - ([2d006d7](https://github.com/BartoszCiesla/crawk/commit/2d006d7ce37cf8d581d394489cc64559b8699983))
- *(graph)* Improve public API documentation - ([d7a98d9](https://github.com/BartoszCiesla/crawk/commit/d7a98d96f05e1c1f6fb2378e8b66ff467af6a4b4))
- *(lib)* Update MSRV from 1.85 to 1.87 - ([c0c6266](https://github.com/BartoszCiesla/crawk/commit/c0c6266d524c62b1084fa7d58eb47bd331fe76bf))
- Document deps command and add binstall option - ([8a6eab1](https://github.com/BartoszCiesla/crawk/commit/8a6eab1335edd35f1d0bb5108e0433686dca8679))

### ⚙️ Miscellaneous Tasks


- *(release)* Build and publish Linux binaries - ([335f05b](https://github.com/BartoszCiesla/crawk/commit/335f05b8656d63433b49695f844fffd19af85084))


## [0.3.0](https://github.com/BartoszCiesla/crawk/compare/v0.2.0...v0.3.0)

### ⛰️ Features


- *(cli)* Add --targets flag to force target column display - ([d690a03](https://github.com/BartoszCiesla/crawk/commit/d690a0333e07a107a2ab71f0d1f51e7ee0cbd2c6))
- *(cli)* Add command aliases for improved ergonomics - ([18bb0cf](https://github.com/BartoszCiesla/crawk/commit/18bb0cf6dcfbc77918c6a16be15e83cb66df2883))
- *(cli)* Add list subcommand to display crate modules - ([364a16f](https://github.com/BartoszCiesla/crawk/commit/364a16f29be84665d8678504d24e09ffcd363af2))
- *(list)* Display root modules with canonical names - ([22c4533](https://github.com/BartoszCiesla/crawk/commit/22c4533032672f9bf82be5fa7e2169e0357769fe))
- *(list)* Add integration test module subtree listing support - ([f34b56f](https://github.com/BartoszCiesla/crawk/commit/f34b56fe9ebb145c71c9964ca525dc3ffababaff))
- *(list)* Add multi-target module listing support - ([a07257b](https://github.com/BartoszCiesla/crawk/commit/a07257bd9fc12d3f2d6441fb5cec343bf014ec46))
- *(list)* Add visibility display with -V/--visibility flag - ([52182d6](https://github.com/BartoszCiesla/crawk/commit/52182d6428660401b3038536d86a10ec3f159587))
- *(logging)* Add info/debug logs for execution flow tracing - ([281699f](https://github.com/BartoszCiesla/crawk/commit/281699f92beb84632f08c41b22f0b034af8dcbe1))
- *(use)* Add integration test module analysis support - ([4a9dc18](https://github.com/BartoszCiesla/crawk/commit/4a9dc185c6e22c8a74b2bd6f0d468a4d2b0fd002))

### 🚜 Refactor


- *(build)* Remove static-build-config feature - ([1d4b380](https://github.com/BartoszCiesla/crawk/commit/1d4b3800f82fb92c096e66d207adb2111a58d866))
- *(discover)* Use explicit as_std_path conversion for Utf8PathBuf - ([59ef95e](https://github.com/BartoszCiesla/crawk/commit/59ef95eb12a262ce2ea9aa409734e7855728905b))
- *(error)* Hide AnalyzerError from public API - ([8e2cc35](https://github.com/BartoszCiesla/crawk/commit/8e2cc35f1e0d0da4220e0f77667c444497ec23d1))
- *(utils)* Simplify TokenTree::Group match arm with guard pattern - ([f78e692](https://github.com/BartoszCiesla/crawk/commit/f78e6927552da11b0b0c76b7b79d510c647df022))
- Deduplicate inline-module descent logic - ([819ed04](https://github.com/BartoszCiesla/crawk/commit/819ed044cec4a2bbaec500e98145c3e6ae53d3e9))

### 📚 Documentation


- *(cli)* Document list subcommand in README - ([1cf7e11](https://github.com/BartoszCiesla/crawk/commit/1cf7e113cd8cf539d958619c671eae9688dfe298))
- *(cli)* Document binary target prefix behavior in use command - ([5317fb0](https://github.com/BartoszCiesla/crawk/commit/5317fb0d6ebec3c847eef89bf1615fda4f29a305))
- *(cli)* Improve help messages for use and list commands - ([09386ed](https://github.com/BartoszCiesla/crawk/commit/09386ed083e8a31e7fde08b48e08bbc0f3339034))

### 🧪 Testing


- *(cache)* Add tests for len and is_empty methods - ([ff3b842](https://github.com/BartoszCiesla/crawk/commit/ff3b842cc46e0026662f9f3f83a1951562276c00))
- *(cache)* Verify get_or_parse calls closure exactly once - ([83fd57c](https://github.com/BartoszCiesla/crawk/commit/83fd57c5b57424f0143997a7a0c0b07ef393c19f))
- *(resolve)* Add glob fallback test for unresolvable modules - ([0000718](https://github.com/BartoszCiesla/crawk/commit/00007183089a2fd5ff8cec45e5daeeffcbb2ed9c))
- *(use_command)* Add path traversal defense integration tests - ([3a9ad42](https://github.com/BartoszCiesla/crawk/commit/3a9ad4272c01de905244a9bac76beca4b021957e))
- *(use_command)* Update snapshot paths to fixtures directory - ([bf88e4e](https://github.com/BartoszCiesla/crawk/commit/bf88e4ee4fc1fbaa07f0b0fa669058947d713b2d))
- *(utils)* Add file size limit test for read_source_file - ([1dc9e1d](https://github.com/BartoszCiesla/crawk/commit/1dc9e1dff471fff9fe8286b5ff54815c93d8516f))
- *(verbosity)* Filter version string from snapshots - ([fbc38d9](https://github.com/BartoszCiesla/crawk/commit/fbc38d9f3722348a97ac226b278296272f247981))
- Add backtrace filtering to exit-code-1 snapshot tests - ([2946849](https://github.com/BartoszCiesla/crawk/commit/2946849638ba8e3d9ce3da5cb7a501479599ec98))

### ⚙️ Miscellaneous Tasks


- *(config)* Exclude local config and AI files from git - ([b430ae3](https://github.com/BartoszCiesla/crawk/commit/b430ae3a1311f8f1f5f11a24a79d7564ac7dfa0b))
- *(metadata)* Add crates.io metadata fields - ([a17b483](https://github.com/BartoszCiesla/crawk/commit/a17b483e61a630071c0cc0e1ab72a64e421a8480))
- Add .envrc with RUST_BACKTRACE=full for local development - ([26d36cf](https://github.com/BartoszCiesla/crawk/commit/26d36cf1da24343843645b5aa303a99fe7dc3cd8))
- Support notes as symlink in gitignore - ([97773b2](https://github.com/BartoszCiesla/crawk/commit/97773b2520d35ff3692a1ff825c0cae5e9057f17))
- Add zizmor pre-commit hook for workflow linting - ([4b774a3](https://github.com/BartoszCiesla/crawk/commit/4b774a39e7dee0b1c40cfb11fefd50a957fd60fc))
- Fix template injection in build-checks job - ([91867bf](https://github.com/BartoszCiesla/crawk/commit/91867bf9a6784deef80a673739ad70b4d03179bb))
- Disable backtrace in multi-target test runs - ([9630f2a](https://github.com/BartoszCiesla/crawk/commit/9630f2ae2ff47cd4ce0aa4dca7b78384e6e2c17a))
- Add multi-target build checks and pre-push validation - ([0cb32a5](https://github.com/BartoszCiesla/crawk/commit/0cb32a5b00db6d168c701a19481f7b2973951e2b))


## [0.2.0](https://github.com/BartoszCiesla/crawk/compare/v0.1.0...v0.2.0)

### ⛰️ Features


- *(discover)* Add workspace root detection and rejection - ([886f6e1](https://github.com/BartoszCiesla/crawk/commit/886f6e19daa5d782d99686504702014ebd79acda))
- *(parser)* Add file size limit to prevent DoS attacks - ([f793d2d](https://github.com/BartoszCiesla/crawk/commit/f793d2d204aa64ad45a2ef4ffdd5059aa92c59d0))
- *(resolve)* Add pub(in path) visibility support in glob expansion - ([af4264e](https://github.com/BartoszCiesla/crawk/commit/af4264e0fb58ed57fcb372f004068559b091f507))
- *(resolve)* Support restricted visibility in glob imports - ([e337b12](https://github.com/BartoszCiesla/crawk/commit/e337b122d8cf9f935fe28796a3427568542cc3db))

### 🐛 Bug Fixes


- *(cli)* Add input validation for module_path argument - ([4b946bc](https://github.com/BartoszCiesla/crawk/commit/4b946bc44f8c2c78cda38bd72332ef7f4210b7c3))
- *(discover)* Add path traversal protection to module resolution - ([08ec2ff](https://github.com/BartoszCiesla/crawk/commit/08ec2ff9589efd6e5ff0544d6a26f2fe9980faba))
- *(error)* Include module path in parse error messages - ([6572458](https://github.com/BartoszCiesla/crawk/commit/65724582ee6f8fcd35b5c67733d5cf3fd2b6ba25))
- *(module)* Correctly resolve inline module dependencies - ([37b95e3](https://github.com/BartoszCiesla/crawk/commit/37b95e3ca1829f8b4364433db6475e154d895370))

### 🚜 Refactor


- *(analyzer)* Extract parse and collection logic - ([1014b62](https://github.com/BartoszCiesla/crawk/commit/1014b62e35f579287aa8520ddf0762243c4758e4))
- *(analyzer)* Eliminate unnecessary clone in file root map - ([7a9b37d](https://github.com/BartoszCiesla/crawk/commit/7a9b37d27838ac8e2e075f32ec35fa5281ebf6c8))
- *(cache)* Extract ParseCache to dedicated module - ([a1327aa](https://github.com/BartoszCiesla/crawk/commit/a1327aa61dce4f9ebb1231b293c431a3ebd48c6f))
- *(cli)* Split monolithic module into focused submodules - ([dba8adf](https://github.com/BartoszCiesla/crawk/commit/dba8adf285ed8227c65579a511b8eba219f38a9b))
- *(cli)* Replace --grouped flag with --format enum - ([b5e1e77](https://github.com/BartoszCiesla/crawk/commit/b5e1e77c6394050562e9e213efdd93be886d99c0))
- *(cli)* Replace process::exit with Result error propagation - ([20dc31d](https://github.com/BartoszCiesla/crawk/commit/20dc31dca799bf291c4e169c728623257b7eaaee))
- *(discover)* Make CrateInfo fields private - ([5a0ea80](https://github.com/BartoszCiesla/crawk/commit/5a0ea8000ae6e55f28faabcf4c3e777c1ff562c1))
- *(error)* Remove Result re-export from crate top-level - ([710a86d](https://github.com/BartoszCiesla/crawk/commit/710a86d4439bd83c0ce0f73fcc3089c6a826229c))
- *(lib)* Split god module into model, error, and analyzer - ([30a85ca](https://github.com/BartoszCiesla/crawk/commit/30a85caa44b1575c1a3e5e6a1896be7fc384194e))
- *(lib)* Split parser and discover into directory modules - ([87421de](https://github.com/BartoszCiesla/crawk/commit/87421de195c71afe91e591d1e75e194d7dd41602))
- *(lib)* Flatten module structure and rename for clarity - ([dde0068](https://github.com/BartoszCiesla/crawk/commit/dde0068c4a72a9b472e7379ef434c411b7b204ec))
- *(model)* Make AnalysisResult fields private with constructor - ([988c6f8](https://github.com/BartoszCiesla/crawk/commit/988c6f855308f5a101ab61687085e65937cec6d1))
- *(model)* Change module_path() return type to &str - ([cd8d9f0](https://github.com/BartoszCiesla/crawk/commit/cd8d9f07c6720aac9edc8b38c98734d2a281eae5))
- *(parser)* Categorize collected references by syntactic role - ([fdf5aa7](https://github.com/BartoszCiesla/crawk/commit/fdf5aa7b78f2a630178724e3c1fbb65580ff1ddd))
- *(parser)* Move test-only methods to cfg(test) impl block - ([6ddfff0](https://github.com/BartoszCiesla/crawk/commit/6ddfff0ccfadb7409cd94a35b002d603f1c30fb2))
- *(parser)* Remove dead include_tests flag and unused methods - ([e815c59](https://github.com/BartoszCiesla/crawk/commit/e815c590a562a7135595b8845b0fd5e19e3f8ee4))
- *(parser)* Remove FileReferences wrapper and clean up dead code - ([7acb8e3](https://github.com/BartoszCiesla/crawk/commit/7acb8e37556f8253318c8b92ff144ae035025bad))
- *(reference)* Hide Segments type from public API - ([0d25b0c](https://github.com/BartoszCiesla/crawk/commit/0d25b0ce46cd87f537aa42771265957ae04b7e4a))
- *(reference)* Extract transformation logic to consumer modules - ([4cde715](https://github.com/BartoszCiesla/crawk/commit/4cde715da72776674130f31aced2c0421ac25a5b))
- *(reference)* Make TypeReference fields private - ([e5f9ba1](https://github.com/BartoszCiesla/crawk/commit/e5f9ba1724ad771b1fa1688e7136c0d444b8866f))
- *(reference)* Fix Segments Deref antipattern - ([0b8262c](https://github.com/BartoszCiesla/crawk/commit/0b8262c9b712b71478a23925c018ea90e15841a1))
- *(resolve)* Deduplicate item visibility extraction logic - ([92155e9](https://github.com/BartoszCiesla/crawk/commit/92155e93237bdec3ecf93ff2b4c865001141a729))
- *(test)* Consolidate test fixtures under fixtures/ directory - ([f3331e8](https://github.com/BartoszCiesla/crawk/commit/f3331e81fa95f529f1010eb8a3337f0a06d334eb))
- Extract shared test detection logic to utils module - ([8efabb0](https://github.com/BartoszCiesla/crawk/commit/8efabb03f5e7abafbfa3a852bf04a855a875ad3a))
- Add #[non_exhaustive] to public enums - ([77356c7](https://github.com/BartoszCiesla/crawk/commit/77356c769de2b5bf1b8c7c3029f006007e2f9ea0))

### 📚 Documentation


- *(model)* Clarify expand_groups and resolve_globs interaction - ([9ec9363](https://github.com/BartoszCiesla/crawk/commit/9ec93633ca530c283ddc1f89eedba9467c71b9da))
- Enhance public API documentation and specify MSRV - ([278579a](https://github.com/BartoszCiesla/crawk/commit/278579ab29066dda552fdf173737bee2d3813704))
- Add origin story explaining the crawk name - ([f7db429](https://github.com/BartoszCiesla/crawk/commit/f7db42907b07df4a894b3bab0bd187fd0cc9c9c3))
- Add comprehensive README with installation and usage guide - ([56e63f5](https://github.com/BartoszCiesla/crawk/commit/56e63f5f4bfafad53a77ce2bc857fb91fdb9115b))

### ⚡ Performance


- *(parser)* Add parse cache and ParseCache type alias - ([1b3ac22](https://github.com/BartoszCiesla/crawk/commit/1b3ac227546311794e1e2ef215e91d36f05515a5))

### 🧪 Testing


- *(discover)* Add unit tests for module path resolution - ([92ef988](https://github.com/BartoszCiesla/crawk/commit/92ef988c5d8f0be16e7fe8e9fc695b894b2153af))
- *(fixtures)* Add pub(in path) test fixtures with glob expansion - ([bf7b43c](https://github.com/BartoszCiesla/crawk/commit/bf7b43c636b064820ec0b8972c1ebba1b7a36fa2))
- *(use_command)* Add coverage for -e -G flag combination - ([a0bbca1](https://github.com/BartoszCiesla/crawk/commit/a0bbca179baf77ae54061a7c9c050e1e0346ce2c))
- *(utils)* Add unit tests for has_cfg_test function - ([99d1a33](https://github.com/BartoszCiesla/crawk/commit/99d1a3348c5da0d54667a1343f5480121e4b1757))
- Add error path and edge case tests - ([9538974](https://github.com/BartoszCiesla/crawk/commit/9538974f0fae1bdacb1ecd185dfa78f906114c84))
- Add comprehensive integration test suite with fixture crate - ([8cd2854](https://github.com/BartoszCiesla/crawk/commit/8cd2854467c4d58bb4413384b17962daa04d7fa2))

### ⚙️ Miscellaneous Tasks


- *(ci)* Configure typos exception for CHANGELOG - ([170b01f](https://github.com/BartoszCiesla/crawk/commit/170b01ff6ca1de886fb2c438ae8c1faa59b7d037))
- *(test)* Remove clippy unwrap_used allow directives - ([a5042e2](https://github.com/BartoszCiesla/crawk/commit/a5042e236490a655d4587234a6da1b491cf1f09d))
- Update taiki-e/install-action to v2.75.7 - ([ff376c1](https://github.com/BartoszCiesla/crawk/commit/ff376c1c9c98cb2537872b00a73756399e2a1dd9))
- Update prek-action to v2.0.1 - ([5480ada](https://github.com/BartoszCiesla/crawk/commit/5480adafda8ff559f49b8eb0eb47a971cb998819))
- Ignore AI assistant and notes files - ([a111243](https://github.com/BartoszCiesla/crawk/commit/a111243cb64c13135095aa7f27a9b8801a1491fb))
- Add clippy.toml and enforce stricter lints - ([2694361](https://github.com/BartoszCiesla/crawk/commit/2694361ec6805513429156fa715f563511055e28))
- Disable semver check in release-plz config - ([cb39bff](https://github.com/BartoszCiesla/crawk/commit/cb39bff00a735e96c5ba2be585ea5a7a2b9f9403))
- Update GitHub Actions workflow dependencies - ([49eda25](https://github.com/BartoszCiesla/crawk/commit/49eda2583b4374fd989e682b3b547936ef63e877))
- Add release environment protection to workflows - ([e8bb04e](https://github.com/BartoszCiesla/crawk/commit/e8bb04e4bfa3f6e984537e2f905a002b1e2f267c))
- Update zizmor-action to v0.5.2 - ([a9e11e7](https://github.com/BartoszCiesla/crawk/commit/a9e11e7eb118ee9f53ebd6aa4ef1020c7ac8c0ce))
- Ignore fixtures/modules/target directory - ([1de080a](https://github.com/BartoszCiesla/crawk/commit/1de080a58468317f7fd9c67b4098532708014364))
- Add cooldown periods to Dependabot configuration - ([b71bc5e](https://github.com/BartoszCiesla/crawk/commit/b71bc5e403651eb4371322df7a6f20e509db32eb))
- Add Dependabot configuration for dependency updates - ([adb16b8](https://github.com/BartoszCiesla/crawk/commit/adb16b8664e658799fb47df063fa89fb319d6424))


## [0.1.0]

### ⛰️ Features


- *(cli)* Add --resolve-globs option to use command - ([bbc0788](https://github.com/BartoszCiesla/crawk/commit/bbc078897e091995bab828869b0bd5cc4f5e0bbd))
- *(cli)* Implement depth truncation for output - ([57fd211](https://github.com/BartoszCiesla/crawk/commit/57fd21125d5bb7ab6572c9a71e6ed69611d62b3d))
- *(cli)* Add --grouped flag for module-organized output - ([2d69ba8](https://github.com/BartoszCiesla/crawk/commit/2d69ba828c94d926350efff02e81606408df6131))
- *(cli)* Add recursive submodule analysis option - ([615b49c](https://github.com/BartoszCiesla/crawk/commit/615b49cf74b955276a8a50da4380438267b46ce6))
- *(cli)* Add file logging support with --log-file option - ([a66e845](https://github.com/BartoszCiesla/crawk/commit/a66e84540240e617291032ab05a5c5bdecd3f4b7))
- *(cli)* Add multi-level verbosity support - ([7feb6ae](https://github.com/BartoszCiesla/crawk/commit/7feb6ae169388516597a97160653f40f960e266e))
- *(cli)* Add depth limiting and improve module resolution - ([b58be33](https://github.com/BartoszCiesla/crawk/commit/b58be33fd6c61c723efc42f6b1d8931d14602c83))
- *(cli)* Add --expand flag to ungroup import statements - ([2bf5796](https://github.com/BartoszCiesla/crawk/commit/2bf5796f8c5bff8a1d96e650241dfd664ffd5622))
- *(cli)* Support nested module paths with :: syntax - ([73e9030](https://github.com/BartoszCiesla/crawk/commit/73e903086772899d64e80569cd3fe79d3c317f31))
- *(cli)* Add argument parsing and expand use statements - ([f6ec0d0](https://github.com/BartoszCiesla/crawk/commit/f6ec0d0830dc834713320af0f2a95dd9b1635d0d))
- *(cli)* Implement basic module dependency analyzer - ([088bf5b](https://github.com/BartoszCiesla/crawk/commit/088bf5b1fadd5caff39333372f3ddcb4e46bb2d4))
- *(lib)* Use structured TypeReference in dependencies - ([756ba9b](https://github.com/BartoszCiesla/crawk/commit/756ba9b523ab27f8f54e5369da412970ddeeb5d7))
- *(module)* Add glob import resolution with inline module support - ([8a982e9](https://github.com/BartoszCiesla/crawk/commit/8a982e96a904445f8291da57867d403ffc7ac9e5))
- *(module)* Resolve relative paths to absolute paths - ([03aa79b](https://github.com/BartoszCiesla/crawk/commit/03aa79bdf9c6b10f56d5759ad3c647e9604804cb))
- *(module)* Add inline module resolution support - ([e4c693d](https://github.com/BartoszCiesla/crawk/commit/e4c693d0d8dc1c981bfbd60453e348b2015d57dc))
- *(module)* Add comprehensive path reference tracking - ([a52e40b](https://github.com/BartoszCiesla/crawk/commit/a52e40b2483869d727b8a15ef8c7766d9f0b64d5))
- *(module)* Add group expansion for import paths - ([7154b8a](https://github.com/BartoszCiesla/crawk/commit/7154b8a01ff893f086b09164d96139a2143c1715))
- *(module)* Add logging and return type references from parse_file - ([2d3db09](https://github.com/BartoszCiesla/crawk/commit/2d3db09e736c8d6dc31d6b50c8f807cdeda1077a))
- *(module)* Add use statement parser and type references - ([79c825f](https://github.com/BartoszCiesla/crawk/commit/79c825f3c3260d417008742376057677f8599d9d))
- *(module)* Add module discovery with cargo metadata - ([1895c09](https://github.com/BartoszCiesla/crawk/commit/1895c09bb73aad6ceeea7f8d579a2fae79a4c01c))
- *(visitor)* Capture all internal crate path references - ([1f66803](https://github.com/BartoszCiesla/crawk/commit/1f66803a66b795d1e643f1414d9e44139fc7ab62))
- Initialize Rust project with hello world - ([dbb34e3](https://github.com/BartoszCiesla/crawk/commit/dbb34e3ee05273dfd8f17fb0a5fd8894cefc65a4))

### 🐛 Bug Fixes


- *(ci)* Correct pre-commit hook type filters for cargo hooks - ([19c409c](https://github.com/BartoszCiesla/crawk/commit/19c409c0dffc36df134b757fc0726b7051a1f016))
- *(module)* Strip binary target prefix from module paths - ([0d5ceee](https://github.com/BartoszCiesla/crawk/commit/0d5ceee814e3c8706edbc153d9e144fd2207df77))
- *(module)* Resolve main binary target modules for glob expansion - ([ed72afc](https://github.com/BartoszCiesla/crawk/commit/ed72afcbf2b437f1702836538bcda24b0b58b702))
- *(module)* Normalize lib alias to crate name in module paths - ([bf5f6d3](https://github.com/BartoszCiesla/crawk/commit/bf5f6d3c25297955b960f30c5c61859ef1f7f0df))
- *(module)* Correct path formatting for nested use statements - ([0f8948d](https://github.com/BartoszCiesla/crawk/commit/0f8948d6fbb02d9bb5473c0b7db5eb9fe0df9000))
- *(use)* Display crate root module name in grouped output - ([5e967ed](https://github.com/BartoszCiesla/crawk/commit/5e967ed264237287588af0ecd8b2a7fa3a990627))
- *(visitor)* Exclude bare self from internal path detection - ([addec05](https://github.com/BartoszCiesla/crawk/commit/addec05c8162061c885a89aa1839e497a272b1f7))

### 🚜 Refactor


- *(cli)* Extract logging configuration into dedicated module - ([fba21a5](https://github.com/BartoszCiesla/crawk/commit/fba21a5b0c800f474793ac4a5ea9abbb2d9382a7))
- *(cli)* Promote path and verbose to global options - ([1898269](https://github.com/BartoszCiesla/crawk/commit/189826913637c9c4a4e6341aff79be1bd24d8763))
- *(cli)* Remove cargo subcommand support - ([83f56a6](https://github.com/BartoszCiesla/crawk/commit/83f56a6d6bb30d0bc9407b832ba15d66f0d525c6))
- *(lib)* Replace manual collection with AST-based analyzer - ([5b446d1](https://github.com/BartoszCiesla/crawk/commit/5b446d14dbfb94bf9268c1f6abd988daa1b7b6c4))
- *(lib)* Reorganize collector and visitor under analysis directory - ([576e7cc](https://github.com/BartoszCiesla/crawk/commit/576e7cc052a2c0d7ad93f58ec0b3dc2eef5a9e2c))
- *(lib)* Reorganize module utilities under module directory - ([58d6a62](https://github.com/BartoszCiesla/crawk/commit/58d6a62855a465a7cef862c2b18cce73c3ef5788))
- *(lib)* Redesign library API with clean separation from CLI - ([822750c](https://github.com/BartoszCiesla/crawk/commit/822750c019c152a644f3afa4c51e9221c4a57d7e))
- *(logging)* Migrate from eprintln to tracing framework - ([52f9ac9](https://github.com/BartoszCiesla/crawk/commit/52f9ac9f91c343a10913cb0ee5fc774768ebaded))
- *(module)* Match binary targets by file stem - ([38c9c01](https://github.com/BartoszCiesla/crawk/commit/38c9c01974a43870e8ba536e26aca24015f4308d))
- *(module)* Remove deprecated analysis module - ([19c4b1b](https://github.com/BartoszCiesla/crawk/commit/19c4b1bfeca8cc2cc7452a14ef409da74e24f684))
- *(module)* Consolidate path suffix into enum type - ([02aa567](https://github.com/BartoszCiesla/crawk/commit/02aa56784d6f5f544dc7a7b75353a39d9f4172c1))
- *(test)* Migrate to insta snapshot testing - ([c230dec](https://github.com/BartoszCiesla/crawk/commit/c230dece5d5a758780d07f7bd01e1dee2b715f46))
- Organize imports and simplify qualified paths - ([d980989](https://github.com/BartoszCiesla/crawk/commit/d980989f0dd6507bca31bb4660d02346892e9244))
- Extract hardcoded strings into named constants - ([37c67d8](https://github.com/BartoszCiesla/crawk/commit/37c67d85d4fe30ac0fab3f3dccddf87e1aac7ff7))
- Apply clippy suggestions for code quality - ([84e7036](https://github.com/BartoszCiesla/crawk/commit/84e70365b77109cf1c443c49debd147f3b447a7c))
- Apply clippy lints and improve code quality - ([4e3210b](https://github.com/BartoszCiesla/crawk/commit/4e3210be06097d118f2146833cebea0716dce941))
- Restructure codebase into modular library - ([04269ce](https://github.com/BartoszCiesla/crawk/commit/04269ce386dc0035bc0acc29373ffcf6957ecc60))

### 📚 Documentation


- *(cli)* Tighten help text for use subcommand - ([9ab9cbf](https://github.com/BartoszCiesla/crawk/commit/9ab9cbf7a728f0d1ee8f3f901601f3a672347ce9))
- *(module)* Remove ignored example documentation - ([790c784](https://github.com/BartoszCiesla/crawk/commit/790c784331e5c627d43ee8e2e5675b27ea125c43))

### 🎨 Styling


- *(lib)* Use imported types instead of qualified paths - ([831038a](https://github.com/BartoszCiesla/crawk/commit/831038a0946044c4e1b36443bb44b247ca15275f))
- Sort dependencies alphabetically in Cargo.toml - ([608d9b4](https://github.com/BartoszCiesla/crawk/commit/608d9b4727b00c7ea3d8c0c05c4231d1dc735b9e))
- Apply cargo fmt formatting - ([0743fb6](https://github.com/BartoszCiesla/crawk/commit/0743fb6d482ba1f0682c0eb4861581c29d5f3aba))

### 🧪 Testing


- *(cli)* Add snapshot tests for command help output - ([3003328](https://github.com/BartoszCiesla/crawk/commit/3003328bced25217e21b3f9479a57f806485b585))
- *(use)* Add comprehensive test coverage for crate name alias - ([15390e3](https://github.com/BartoszCiesla/crawk/commit/15390e30cfd47821511a2e991de14a658860059b))
- *(use)* Add comprehensive snapshot tests for module analysis flags - ([d3d5c05](https://github.com/BartoszCiesla/crawk/commit/d3d5c05587f9c7b8aedb8dbf43c61e2e20c9cd55))
- Add integration test framework for CLI commands - ([804bff2](https://github.com/BartoszCiesla/crawk/commit/804bff21ef3cd325525203b8e1420b3f54e02036))
- Add comprehensive unit tests for core modules - ([119e566](https://github.com/BartoszCiesla/crawk/commit/119e5668f278b3cce57e8614859df4b0dcb7fb1a))

### ⚙️ Miscellaneous Tasks


- *(test)* Add insta snapshot testing support - ([e6e264f](https://github.com/BartoszCiesla/crawk/commit/e6e264fe6b273266100bfb5dd609bfeaeb18cf8d))
- Initialize changelog for release automation - ([96ae7d7](https://github.com/BartoszCiesla/crawk/commit/96ae7d716f3209d314e9a823406201798f355a3b))
- Add GitHub Actions workflows and release automation - ([d78defa](https://github.com/BartoszCiesla/crawk/commit/d78defa7d0af6d4919e47ba97e07c0d1db7f2631))
- Add IDE directories and log file to gitignore - ([953ae97](https://github.com/BartoszCiesla/crawk/commit/953ae976cc48b4b37ef1379aaf3cdbe1178dd3d2))
- Exclude snapshot files from trailing-whitespace check - ([5927b05](https://github.com/BartoszCiesla/crawk/commit/5927b056c73e33e48f63bf321eb891316b726548))
- Add pre-commit configuration with comprehensive hooks - ([39ff7c5](https://github.com/BartoszCiesla/crawk/commit/39ff7c51dec0c578f165f0ff9f7423e84f895ae7))
- Ignore IDE configuration directories - ([e9320d2](https://github.com/BartoszCiesla/crawk/commit/e9320d2f1f363b16987c7afadcf72262c95bd923))

### Build


- *(test)* Configure integration test name to fix snapshot file naming - ([6af48ee](https://github.com/BartoszCiesla/crawk/commit/6af48eeb8d432a917a8715b7480ebaa2634eefab))
- Make build script optional with static-build-config feature - ([497219d](https://github.com/BartoszCiesla/crawk/commit/497219d565811f5132fd7ce7cf7ca292be73effb))
- Add version metadata and build-time constants - ([e9cfb0a](https://github.com/BartoszCiesla/crawk/commit/e9cfb0a0b095290fab718734d54df47bdfe4b6a1))
- Add justfile for development commands - ([c787514](https://github.com/BartoszCiesla/crawk/commit/c787514ae56f86b44052d2187837256d0c828477))
- Pin Rust toolchain to version 1.93.0 - ([afa9796](https://github.com/BartoszCiesla/crawk/commit/afa97961db5826e6927b3b74c3b1a5bb0a1b5f43))
