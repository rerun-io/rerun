#include "clear.hpp"

#include "../compiler_utils.hpp"

// <CODEGEN_COPY_TO_HEADER>
#include "../rerun_sdk_export.hpp"

// </CODEGEN_COPY_TO_HEADER>

// Uncomment for better auto-complete while editing the extension.
// #define EDIT_EXTENSION

namespace rerun {
    namespace archetypes {

#ifdef EDIT_EXTENSION
        struct ClearExt {
            rerun::components::ClearIsRecursive clear;

            // <CODEGEN_COPY_TO_HEADER>

            RERUN_SDK_EXPORT static const Clear FLAT;

            [[deprecated(
                "Recursive clears are deprecated. Log `Clear::FLAT` on each entity instead."
            )]]
            RERUN_SDK_EXPORT static const Clear RECURSIVE;

            /// Creates a clear, which is flat unless `_is_recursive` is `true`.
            ///
            /// Recursive clears are deprecated and will be removed in a future release.
            /// Log a flat clear on each entity instead.
            Clear(bool _is_recursive = false)
                : Clear(components::ClearIsRecursive(_is_recursive)) {}

            // </CODEGEN_COPY_TO_HEADER>
        };
#endif

        const Clear Clear::FLAT = Clear(false);

        // TODO(RR-6225): remove
        RR_PUSH_WARNINGS
        RR_DISABLE_DEPRECATION_WARNING
        const Clear Clear::RECURSIVE = Clear(true);
        RR_POP_WARNINGS
    } // namespace archetypes
} // namespace rerun
