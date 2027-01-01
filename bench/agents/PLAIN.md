# Pilot of the plain form

Haiku 5.5, one submission and at most four repairs, no tools. Tokens count input and output of all attempts, failed ones too, and are divided by accepted stages. "Without harness" leaves out the 968 input tokens that the `claude` command adds to every request.

## Held-out tasks

24 tasks that nobody tuned for, written before the plain form, used once. Three samples, 81 stages for each language. [Raw data](heldout-1.json).

| | Larp plain | Rust | Python |
| --- | ---: | ---: | ---: |
| Accepted stages | 76 | 79 | 79 |
| First submission correct | 55 | 79 | 78 |
| First submission builds | 62 | 81 | 81 |
| Requests | 102 | 81 | 82 |
| Tokens per accepted stage | 2,737 | 2,559 | 2,030 |
| Without harness | 1,438 | 1,567 | 1,025 |
| US dollars | 0.077 | 0.083 | 0.061 |

**Larp loses.** The target was below 2,000 tokens with at least as many accepted stages as Rust. It missed both. Larp writes less, 1,438 against 1,567 tokens without the harness, but needs 21 requests more, and each one costs 968 tokens before the model reads a word. Python itself, with nothing to learn, needs 2,030, so 2,000 is out of reach with this harness.

What the 26 failed first submissions of Larp met:

- A float infinity as the start of a minimum turns an int into a float, and `2` prints as `2.0`. A wrong output, 3 submissions.
- A list that holds two types, or changes its type in place, 11 submissions.
- `bytearray`, `itertools`, `decimal`, `zlib`, 7 submissions.
- An unsigned number above 63 bits without a comparison that shows the need, 3 submissions and never accepted.
- An error of the model that CPython shows too, 1 submission, and 1 stage that did not start after it.

## Tuning tasks

14 stages of `tasks.py` for each sample. The card was chosen here.

| Run | Samples | Accepted | Tokens per accepted stage | Without harness | US dollars |
| --- | ---: | ---: | ---: | ---: | ---: |
| Larp, prefix form, card of 0.6 | 1 | 12/14 | 5,986 | 4,862 | 0.021 |
| Rust | 1 | 12/14 | 2,988 | 1,944 | 0.015 |
| Python | 1 | 14/14 | 2,053 | 1,089 | 0.011 |
| Trial card a, run by CPython | 1 | 11/14 | 3,255 | 2,021 | 0.015 |
| Trial card b, not gradable | 1 | 0/14 | | | 0.017 |
| Trial card c, run by CPython | 1 | 13/14 | 2,709 | 1,669 | 0.014 |
| Plain, card d with all limits | 1 | 13/14 | 2,689 | 1,647 | 0.014 |
| Plain, card d again | 2 | 27/28 | 3,038 | 2,037 | 0.031 |
| Plain, card e with the rules for ints | 2 | 26/28 | 2,770 | 1,649 | 0.028 |
| Plain, card f, two sentences and the imports | 2 | 24/28 | 2,606 | 1,362 | 0.024 |
| Plain, card g, f and "as short as you can" | 2 | 25/28 | 2,598 | 1,438 | 0.025 |
| Card f after 128-bit ints, `SystemExit`, `fsum` | 3 | 38/42 | 2,053 | 1,006 | 0.029 |
| Card h, f and "values of one type" | 3 | 41/42 | 2,320 | 1,306 | 0.037 |

Card f is `docs/card.md`. Every rule in the card costs more in thinking than in reading. All runs together cost about 0.50 US dollars.
