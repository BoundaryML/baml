use crate::cdsl::isa::TargetIsa;
use crate::cdsl::settings::SettingGroupBuilder;

pub(crate) fn define() -> TargetIsa {
    let mut settings = SettingGroupBuilder::new("arm64");

    settings.add_bool(
        "has_lse",
        "Has Large System Extensions (FEAT_LSE) support.",
        "",
        false,
    );
    settings.add_bool(
        "has_lse2",
        "Has Large System Extensions 2 (FEAT_LSE2, ARMv8.4-A) support; enables \
         single-copy 128-bit atomic LDP/STP for aligned i128 atomic_load/atomic_store.",
        "",
        false,
    );
    settings.add_bool(
        "sdiv_unchecked",
        "64-bit `sdiv` and `srem` emit no checks: the embedder guarantees the \
         divisor is nonzero, and the minimum integer divided by -1 returns the \
         minimum integer, which is what the hardware `sdiv` produces.",
        "",
        false,
    );
    settings.add_bool(
        "has_pauth",
        "Has Pointer authentication (FEAT_PAuth) support; enables the use of \
         non-HINT instructions, but does not have an effect on code generation \
         by itself.",
        "",
        false,
    );
    settings.add_bool(
        "has_fp16",
        "Use half-precision floating point (FEAT_FP16) instructions.",
        "",
        false,
    );
    settings.add_bool(
        "has_dotprod",
        "Has Dot Product (FEAT_DotProd) support; enables lowering i8 dot \
         products (e.g. the relaxed-SIMD i8x16 dot) to SDOT/UDOT instead of \
         a smull/saddlp widening fallback.",
        "",
        false,
    );
    settings.add_bool(
        "has_i8mm",
        "Has Int8 Matrix Multiplication (FEAT_I8MM) support; enables lowering \
         the mixed unsigned-by-signed i8 dot product to USDOT instead of a \
         umull/smull + saddlp widening fallback.",
        "",
        false,
    );
    settings.add_bool(
        "sign_return_address_all",
        "If function return address signing is enabled, then apply it to all \
        functions; does not have an effect on code generation by itself.",
        "",
        false,
    );
    settings.add_bool(
        "sign_return_address",
        "Use pointer authentication instructions to sign function return \
         addresses; HINT-space instructions using the A key are generated \
         and simple functions that do not use the stack are not affected \
         unless overridden by other settings.",
        "",
        false,
    );
    settings.add_bool(
        "sign_return_address_with_bkey",
        "Use the B key with pointer authentication instructions instead of \
        the default A key; does not have an effect on code generation by \
        itself. Some platform ABIs may require this, for example.",
        "",
        false,
    );
    settings.add_bool(
        "use_bti",
        "Use Branch Target Identification (FEAT_BTI) instructions.",
        "",
        false,
    );
    settings.add_bool(
        "use_csdb",
        "Use the `csdb` instruction when spectre mitigations are enabled",
        "",
        false,
    );

    TargetIsa::new("arm64", settings.build())
}
