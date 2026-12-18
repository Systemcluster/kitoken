# kitoken

[![Crates.io](https://img.shields.io/crates/v/kitoken)](https://crates.io/crates/kitoken)
[![NPM](https://img.shields.io/npm/v/kitoken)](https://www.npmjs.com/package/kitoken)
[![PyPI](https://img.shields.io/pypi/v/kitoken)](https://pypi.org/project/kitoken)
[![Tests & Checks](https://img.shields.io/github/actions/workflow/status/Systemcluster/kitoken/tests.yml?label=tests%20%26%20checks)](https://github.com/Systemcluster/kitoken/actions/workflows/tests.yml)

**Tokenizer for language models.**

<sup>**Tokenize text for Llama, Gemini, GPT-5, DeepSeek, Mistral and many others; in the web, on the client and any platform.**</sup>

```rust
use kitoken::Kitoken;
let encoder = Kitoken::from_web("hf:Qwen/Qwen3.5-9B")?;

let tokens = encoder.encode("Your future belongs to me.", true)?;
let string = String::from_utf8(encoder.decode(&tokens, true)?)?;

assert!(string == "Your future belongs to me.");
```

## Overview

Kitoken is a fast and versatile tokenizer for language models compatible with [SentencePiece](https://github.com/google/sentencepiece), [HuggingFace Tokenizers](https://github.com/huggingface/tokenizers), [OpenAI Tiktoken](https://github.com/openai/tiktoken) and [Mistral Tekken](https://docs.mistral.ai/guides/tokenization), supporting BPE, Unigram and WordPiece tokenization.

- **Fast and efficient tokenization**\
  Faster than most other tokenizers in both common and uncommon scenarios; see the [benchmarks](#benchmarks) for comparisons with different datasets.
- **Runs in all environments**\
  Native in Rust and with bindings for [Web](./packages/javascript), [Node](./packages/javascript) and [Python](./packages/python); see [kitoken.dev](https://kitoken.dev) for a web demo.
- **Supports input and output processing**\
  Including unicode-aware normalization, pre-tokenization and post-processing options.
- **Compact data encoding**\
  Definitions are stored in an efficient binary format and without merge list.

See also [`kitoken-cli`](./packages/cli) for Kitoken in the command line.

## Compatibility

Kitoken can load and convert most existing tokenizer formats. Every supported format is [tested](./tests) against the original implementation across a wide variety of inputs to ensure correctness and compatibility.

> [!NOTE]
> Most models on [Hugging Face](https://huggingface.co) are supported. Just take the `tokenizer.json` or `spiece.model` and load it into Kitoken.

Kitoken aims to be output-identical with existing implementations for all models. <sup>See the notes below for differences in specific cases.</sup>

### SentencePiece

```rust
let encoder = Kitoken::from_file("models/gemma.model")?;
```

Kitoken can convert and initialize with SentencePiece models in `BPE` and `Unigram` format.

- `BPE` models are converted to `BytePair` definitions in character mode. A merge list is generated and sorted using the token scores, which is then used to sort the vocabulary by merge priority. The scores and the merge list are then discarded.
- `Unigram` models are converted to `Unigram` definitions retaining the token scores.

If the model does not contain a trainer definition, `Unigram` is assumed as the default encoding mode. Normalization options and the unicode normalization scheme are taken from the contained normalizer definition and converted to the respective Kitoken configurations.

<details>
<summary>Notes</summary>

- <sup>SentencePiece uses [different `nfkc` normalization rules in the `nmt_nfkc` and `nmt_nfkc_cf` schemes](https://github.com/google/sentencepiece/blob/master/doc/normalization.md) than during regular `nfkc` normalization, preventing the normalization of `～` to `~`. Kitoken uses the regular `nfkc` normalization rules for `nmt_nfkc` and `nmt_nfkc_cf`.</sup>
- <sup>SentencePiece's implementation of Unigram merges pieces with the same merge priority in a different order depending on preceding non-encodable pieces. Kitoken always merges pieces with the same merge priority in the same order, matching the behavior of Tokenizers.</sup>

</details>

### Tokenizers

```rust
let encoder = Kitoken::from_file("models/llama4.json")?;
```

Kitoken can convert and initialize with HuggingFace Tokenizers definitions for `BPE`, `Unigram` and `WordPiece` models.

- `BPE` models are converted to `BytePair` definitions. The included merge list is used to sort the vocabulary by merge priority and is then discarded.
- `Unigram` models are converted to `Unigram` definitions retaining the token scores.
- `WordPiece` models are converted to `WordPiece` definitions.

Normalization, pre-tokenization, post-processing and decoding options contained in the definition are converted to the respective Kitoken configurations.

Some normalization, post-processing and decoding options used by Tokenizers are used for converting alternative token-byte representations during encoding and decoding. Kitoken always stores and operates on tokens as byte sequences, and will use these options to pre-normalize the vocabulary during conversion.

<details>
<summary>Notes</summary>

- <sup>Tokenizers skips over non-encodable pieces and attempts to merge the surrounding ones when using an incomplete vocabulary without an `unk` token. Kitoken always considers non-encodable pieces as un-mergeable and encodes the surrounding pieces individually. This can affect models that exploit the behavior of Tokenizers with a deliberately restricted vocabulary.</sup>
- <sup>Tokenizers normalizes inputs character-by-character, while Kitoken normalizes inputs as one. This can result in differences during case-folding in some cases. For example, greek letter `Σ` has two lowercase forms, `σ` for within-word and `ς` for end-of-word use. Tokenizers will always lowercase `Σ` to `σ`, while Kitoken will lowercase it to either depending on the context.</sup>
- <sup>Tokenizers doesn't merge Metaspace replacement characters in inputs with spaces during encoding. Kitoken merges both as the same, matching the behavior of SentencePiece.</sup>

</details>

### Tiktoken

```rust
let encoder = Kitoken::from_file("models/o200k_base.tiktoken")?;
```

Tiktoken is a `BPE` tokenizer used by OpenAI for GPT-3 and newer models and uses `BytePair` tokenization in byte mode.

Tiktoken definitions contain a sorted vocabulary of base64 encoded bytes and corresponding token ids without any additional metadata. Special tokens and the split regex are expected to be provided separately, but will be inferred from the data for common models including GPT-3, GPT-4, GPT-4o, GPT-5 and others including Kimi and Llama 4.
For other models, or depending on the data and requirements, these values can be adjusted manually.

### Tekken

```rust
let encoder = Kitoken::from_file("models/mistral.json")?;
```

Tekken is a `BPE` tokenizer based on Tiktoken, used by Mistral for NeMo and newer models and uses `BytePair` tokenization in byte mode.

Tekken definitions contain a sorted vocabulary of base64 encoded bytes and corresponding token ids, as well as metadata including the split regex and special tokens.

## Performance

Kitoken uses merge-list-free variations of the BPE algorithm and a reversed variation of the Unigram algorithm. The basis for the merge-list-free BPE algorithm was inspired by [Tiktoken](https://github.com/openai/tiktoken), which has similarly good performance characteristics with common tokenization inputs. However, Kitoken can be much faster with inputs that fail to split during pre-tokenization by falling back to a priority-queue-based implementation when optimal.

The core tokenization functions are optimized for multiple CPU architectures and make use of SIMD instructions where available. Kitoken also avoids memory allocations and copying of data to great extent, and most operations are performed in-place and buffers are reused where possible.

Split expressions are parsed into ordered alternatives. The compiler compares
normalized branch structure and Unicode classes, then fuses compatible
alternatives into specialized scanners. This combines the GPT-2, cl100k,
Llama 3/4, o200k and Qwen fast loops with support for equivalent regex spellings,
Mistral's contraction-free words and Kimi's separate Han runs. Other supported
expressions use the general character-run plan; no full-pattern string match
is needed to select the fast loops.
The compiler handles greedy and possessive runs, optional prefixes, bounded
numbers, finite literal alternatives, optional suffixes, and single-character
negative lookahead. Character-based dispatch skips alternatives that cannot
match, without changing leftmost-first priority or Unicode case folding.
Unsupported expressions (including empty matches, backreferences and general
lookaround) retain the original regex engine. A linear scan-work budget also
falls back to that engine when failed starts would repeatedly rescan long runs.

Plans are built once per regex, with immutable lookup data shared by clones
without locks or per-call compilation. Unicode categories come from the regex
engine's tables; fused scanners share category tables and general plans use
deduplicated pages. No input chunks are cached by
the scanner, and it remains single-threaded. Character-BPE conversion splits
at metaspace boundaries only when the vocabulary proves that merges cannot
cross them, retaining exceptions for tokens spanning words.

Encoders consume pieces borrowed from normalized text. A single fused `Match`
or `Isolate` split streams directly into the encoder without collecting match
ranges or allocating a part per word. Cache offsets belong to the raw parts
between extracted special tokens, not to individual words.

BPE stores token IDs and merge ranks together. It uses direct lookups for
bytes, byte pairs and three-byte UTF-8 sequences, packed short-token keys,
and a bounded per-call memo for repeated multi-token pieces. The memo borrows input
and reuses ranges in the output rather than allocating token vectors. It is
discarded after each encoding call and is independent of the raw-part cache.

For short non-ASCII pieces, byte BPE can start with pairs and three-byte
characters already merged. Vocabulary-derived priority bounds on both sides
must rule out competing merges, including ones that would become available
too early. Otherwise the encoder starts from individual bytes. Long pieces
use the heap directly. The direct BPE tables use up to 1.5 MiB per model;
the compiled classification tables are shared by regex clones.

### Measuring single-threaded encoding

Use the `performance` profile for native throughput. The encoding example and
Criterion benchmarks disable the raw-part cache so repeated documents still
exercise normalization, splitting and BPE:

```shell
MODEL=tokenizers/llama4.json DATASET=pride_and_prejudice.txt ITERS=10 \
  cargo run --profile performance --example encode
```

`MODEL` is relative to `tests/models`, and `DATASET` to `benches/data` (absolute
paths also work). Set `LINES=1` to encode separate lines, or
`CACHE_CAPACITY=1024` to measure repeated-input caching separately. The example
reports first-pass latency, a token checksum, and repeated-pass throughput.

Compare identical model files and input bytes, verify token IDs outside the
timer, and distinguish fresh inputs from cache-warmed replays. In Python,
materialize the same output type for every library: timing an encoding handle
or NumPy array is not equivalent to constructing a Python list. Force competing
libraries to one worker, including libraries that parallelize a single input.
End-to-end throughput, rather than a split or merge microbenchmark, is the
acceptance measure.

On an Apple M5 Max, paired runs against `e575380` with the raw-part cache disabled
gave the following full-document English throughput (MB/s):

| Model | Before | After |
| --- | ---: | ---: |
| GPT-2 | 64.01 | 113.24 |
| cl100k | 41.32 | 173.68 |
| Llama 4 | 54.27 | 163.74 |
| Gemma 3 | 8.28 | 77.98 |

These runs used `cargo build --profile profiling --example encode`, followed by
`ITERS=5 MODEL=... DATASET=pride_and_prejudice.txt target/profiling/examples/encode`
(50 encodings, excluding initialization). All 12 full-document and six
line-by-line model/dataset comparisons retained their baseline token checksums.
This is not a claim of parity with every competitor: with one worker and Python
list output, fresh Llama 4 Japanese input measured about 33 MB/s versus
126 MB/s for toks 0.4.0. Repeated-input cache results are a separate workload.

The alternative compiler was also compared against `b11793d` on the same
machine, using the `performance` profile, `CACHE_CAPACITY=0` and `ITERS=3`.
Medians of three alternating before/after samples gave these complete-encoding
English results (MB/s):

| Model | Before | After |
| --- | ---: | ---: |
| Mistral 3.5 | 69.08 | 165.30 |
| R1 | 55.31 | 122.15 |
| Kimi K2 | 58.45 | 154.26 |

R1 and Kimi K2 Japanese throughput improved by 26% and 41%, respectively.
All 24 model/corpus comparisons retained their baseline token checksums.
The first compiler revision retained separate specialized scanners: replacing
them with the general plan regressed Llama 4 English throughput by about 10%.
Results for that revision's
GPT-2, cl100k, Llama 4, Qwen and Gemma 3 varied by roughly -4% to +2%.
Mistral and Kimi's exhaustive Unicode workloads remained 2-4% slower.
These measurements do not establish parity with competing libraries.

The combined revision instead selects fused scanners from compiled branch
structure. Against the preceding implementation (specialized scanners plus a
general-plan fallback), five alternating samples with `ITERS=10` measured:

| Model / corpus | Before (MB/s) | Combined (MB/s) |
| --- | ---: | ---: |
| Llama 4 / English | 177.64 | 172.49 |
| Mistral 3.5 / English | 161.43 | 169.77 |
| Kimi K2 / English | 155.58 | 172.44 |
| Kimi K2 / Japanese | 64.61 | 67.86 |

This adds about 5% English throughput for Mistral and 11% for Kimi; Llama 4
remains about 3% slower in this comparison. All 24 full-document model/corpus
comparisons retained their token checksums. Cold-start peak process memory
was roughly unchanged for Llama and slightly lower for Mistral and Kimi. These are native,
single-threaded, raw-part-cache-disabled measurements, not competitor results.

Against `d472495` on Windows x64 (Ryzen 9 9950X3D2), the streaming and BPE
changes gave these full-document MB/s medians over three alternating paired
runs with the `performance` profile, `CACHE_CAPACITY=0` and `ITERS=3`:

| Model | English before | English after | Japanese before | Japanese after |
| --- | ---: | ---: | ---: | ---: |
| Llama 4 (Tokenizers) | 134.84 | 208.87 | 25.54 | 110.81 |
| cl100k (Tiktoken) | 146.98 | 233.72 | 28.63 | 116.93 |
| GPT-2 (Tokenizers) | 126.18 | 199.19 | 37.99 | 49.19 |
| Gemma 3 (SentencePiece) | 58.03 | 68.29 | 59.97 | 80.18 |

The same four models improved by 13–55% on `utf8_sequence_0x10ffff.txt`.
Checksums matched for all 12 full documents and eight English and Japanese
line-by-line comparisons.

### Benchmarks

Benchmarks were performed on a MacBook Pro M4 Max using each libraries Python bindings with [tokenizer-bench](https://github.com/Systemcluster/tokenizer-bench).

#### Gemma 3

<img src="./benches/encode_gemma3_time.svg" width="100%" alt="Encoding Benchmark: Gemma 3, time in seconds, 1000 iterations"/>

<details>
<summary>Encoding throughput</summary>
<img src="./benches/encode_gemma3_throughput.svg" width="100%" alt="Encoding Benchmark: Gemma 3, throughput in MB/s"/>
</details>

#### Llama 4

<img src="./benches/encode_llama4_time.svg" width="100%" alt="Encoding Benchmark: Llama 4, time in seconds, 1000 iterations"/>

<details>
<summary>Encoding throughput</summary>
<img src="./benches/encode_llama4_throughput.svg" width="100%" alt="Encoding Benchmark: Llama 4, throughput in MB/s"/>
</details>

#### Datasets

- **Pride and Prejudice**: A text document containing *Pride and Prejudice* by Jane Austen. This data is a good representation for common English-language inputs containing a mix of short and long paragraphs.

- **UTF-8 Sequence**: A text document containing a single-line UTF-8 sequence. This data is a good representation of inputs that stress pre-tokenization.

- **Wagahai**: A text document containing *Wagahai wa Neko de Aru* by Natsume Sōseki. This data is a good representation for Japanese-language inputs containing many long paragraphs.
