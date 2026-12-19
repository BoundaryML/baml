use crate::{baml_db, baml_ty};

test_deserializer!(
    test_word_quoted_example_sentence,
    r#"{
  word: фрукт,
  translations: [
    {
      translation: fruit,
      partOfSpeech: noun,
      exampleSentence: "Я люблю есть фрукт после обеда.",
      exampleSentenceTranslation: I like to eat fruit after lunch,
    }
  ],
}"#,
    baml_ty!(Word),
    baml_db! {
        class Definition {
            definition: string @alias("translation"),
            partOfSpeech: string,
            exampleSentence: string,
            exampleTranslation: string @alias("exampleSentenceTranslation"),
        }
        class Word {
            word: string,
            definitions: [Definition] @alias("translations"),
        }
    },
    {
        "word": "фрукт",
        "definitions": [
            {
                "definition": "fruit",
                "partOfSpeech": "noun",
                "exampleSentence": "Я люблю есть фрукт после обеда.",
                "exampleTranslation": "I like to eat fruit after lunch"
            }
        ]
    }
);

macro_rules! word_unquoted_example {
    ($name:ident, $sentence:literal, $expected:literal) => {
        test_deserializer!(
            $name,
            concat!(
                "{\n  word: фрукт,\n  translations: [\n    {\n",
                "      translation: fruit,\n      partOfSpeech: noun,\n",
                "      exampleSentence: ", $sentence, ",\n",
                "      exampleSentenceTranslation: I like to eat fruit after lunch,\n",
                "    }\n  ],\n}"
            ),
            baml_ty!(Word),
            baml_db! {
                class Definition {
                    definition: string @alias("translation"),
                    partOfSpeech: string,
                    exampleSentence: string,
                    exampleTranslation: string @alias("exampleSentenceTranslation"),
                }
                class Word {
                    word: string,
                    definitions: [Definition] @alias("translations"),
                }
            },
            {
                "word": "фрукт",
                "definitions": [
                    {
                        "definition": "fruit",
                        "partOfSpeech": "noun",
                        "exampleSentence": $expected,
                        "exampleTranslation": "I like to eat fruit after lunch"
                    }
                ]
            }
        );
    };
}

word_unquoted_example!(
    test_factor_cyrillic_with_period,
    "Я люблю есть фрукт после обеда.",
    "Я люблю есть фрукт после обеда."
);

word_unquoted_example!(
    test_factor_cyrillic_no_period,
    "Я люблю есть фрукт после обеда",
    "Я люблю есть фрукт после обеда"
);

word_unquoted_example!(
    test_factor_ascii_with_period,
    "I love eating fruit after lunch.",
    "I love eating fruit after lunch."
);

word_unquoted_example!(
    test_factor_ascii_no_period,
    "I love eating fruit after lunch",
    "I love eating fruit after lunch"
);

word_unquoted_example!(
    test_factor_cyrillic_internal_period,
    "Я люблю. есть фрукт после обеда",
    "Я люблю. есть фрукт после обеда"
);

word_unquoted_example!(test_factor_cyrillic_single_word, "фрукт", "фрукт");

word_unquoted_example!(test_factor_cyrillic_two_words, "Я люблю", "Я люблю");

word_unquoted_example!(test_factor_greek_single_word, "καλημέρα", "καλημέρα");

word_unquoted_example!(test_factor_cyrillic_3_words, "Я люблю есть", "Я люблю есть");
word_unquoted_example!(
    test_factor_cyrillic_4_words,
    "Я люблю есть фрукт",
    "Я люблю есть фрукт"
);
word_unquoted_example!(
    test_factor_cyrillic_5_words,
    "Я люблю есть фрукт после",
    "Я люблю есть фрукт после"
);

word_unquoted_example!(test_factor_ascii_3_words, "a b c", "a b c");
word_unquoted_example!(test_factor_ascii_6_words, "a b c d e f", "a b c d e f");

word_unquoted_example!(
    test_factor_cyrillic_long_single_word,
    "ялюблюестьфруктпослеобеда",
    "ялюблюестьфруктпослеобеда"
);

word_unquoted_example!(test_bytes_06l_12b, "абвгде", "абвгде");
word_unquoted_example!(test_bytes_07l_14b, "абвгдеж", "абвгдеж");
word_unquoted_example!(test_bytes_08l_16b, "абвгдежз", "абвгдежз");
word_unquoted_example!(test_bytes_09l_18b, "абвгдежзи", "абвгдежзи");
word_unquoted_example!(test_bytes_10l_20b, "абвгдежзик", "абвгдежзик");

word_unquoted_example!(test_disambig_10chars_19bytes, "абвгдежзиx", "абвгдежзиx");
word_unquoted_example!(
    test_disambig_ascii_20chars,
    "abcdefghijklmnopqrst",
    "abcdefghijklmnopqrst"
);
word_unquoted_example!(test_disambig_11l_22b, "абвгдежзикл", "абвгдежзикл");

test_deserializer!(
    test_word_unquoted_example_sentence,
    r#"{
  word: фрукт,
  translations: [
    {
      translation: fruit,
      partOfSpeech: noun,
      exampleSentence: Я люблю есть фрукт после обеда.,
      exampleSentenceTranslation: I like to eat fruit after lunch,
    }
  ],
}"#,
    baml_ty!(Word),
    baml_db! {
        class Definition {
            definition: string @alias("translation"),
            partOfSpeech: string,
            exampleSentence: string,
            exampleTranslation: string @alias("exampleSentenceTranslation"),
        }
        class Word {
            word: string,
            definitions: [Definition] @alias("translations"),
        }
    },
    {
        "word": "фрукт",
        "definitions": [
            {
                "definition": "fruit",
                "partOfSpeech": "noun",
                "exampleSentence": "Я люблю есть фрукт после обеда.",
                "exampleTranslation": "I like to eat fruit after lunch"
            }
        ]
    }
);

test_deserializer!(
    test_word_exact_discord_report,
    "{\n  word: фрукт,\n  translations: [\n    {\n      translation: fruit,\n      partOfSpeech: noun,\n      exampleSentence: Я люблю есть фрукт после обеда.,\n      exampleSentenceTranslation: I like to eat fruit after lunch.,\n    }\n  ],\n}",
    baml_ty!(Word),
    baml_db! {
        class Definition {
            definition: string @alias("translation"),
            partOfSpeech: string,
            exampleSentence: string,
            exampleTranslation: string @alias("exampleSentenceTranslation"),
        }
        class Word {
            word: string,
            definitions: [Definition] @alias("translations"),
        }
    },
    {
        "word": "фрукт",
        "definitions": [
            {
                "definition": "fruit",
                "partOfSpeech": "noun",
                "exampleSentence": "Я люблю есть фрукт после обеда.",
                "exampleTranslation": "I like to eat fruit after lunch."
            }
        ]
    }
);
