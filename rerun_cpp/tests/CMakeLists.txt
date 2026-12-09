cmake_minimum_required(VERSION 3.16...3.27)

# Catch2:
Include(FetchContent)
FetchContent_Declare(
    Catch2
    GIT_REPOSITORY https://github.com/catchorg/Catch2.git
    GIT_TAG v3.4.0
)

# To avoid that tests to not pass on Windows with BUILD_SHARED_LIBS=ON
# because the loader can't find Catch2.dll, we always compile Catch2 as static
if(WIN32 AND BUILD_SHARED_LIBS)
    set(BUILD_SHARED_LIBS_RERUN_SDK ${BUILD_SHARED_LIBS})
    set(BUILD_SHARED_LIBS OFF)
endif()

FetchContent_MakeAvailable(Catch2)

if(WIN32 AND BUILD_SHARED_LIBS_RERUN_SDK)
    set(BUILD_SHARED_LIBS ${BUILD_SHARED_LIBS_RERUN_SDK})
endif()

file(GLOB_RECURSE rerun_sdk_tests_SRC CONFIGURE_DEPENDS
    "*.hpp"
    "*.cpp"
)

# Add readme snippets to the tests to make sure they keep compiling.
list(APPEND rerun_sdk_tests_SRC "../docs/readme_snippets.cpp")

add_executable(rerun_sdk_tests ${rerun_sdk_tests_SRC})

rerun_strict_warning_settings(rerun_sdk_tests)

# Include arrow explicitly again, otherwise the arrow headers won't be found.
target_link_libraries(rerun_sdk_tests PRIVATE loguru::loguru Catch2::Catch2 rerun_sdk rerun_arrow_target)

# Compile every SDK header in its own translation unit.
# A header that relies on another header for its includes then fails here,
# instead of in a user's project with a different standard library.
set(rerun_sdk_headers ${rerun_sdk_SRC})
list(FILTER rerun_sdk_headers INCLUDE REGEX "\\.hpp$")
set(rerun_sdk_self_contained_headers_SRC "")
foreach(header IN LISTS rerun_sdk_headers)
    file(RELATIVE_PATH SELF_CONTAINED_HEADER "${RERUN_CPP_SOURCE_DIR}" "${header}")
    string(MAKE_C_IDENTIFIER "${SELF_CONTAINED_HEADER}" header_id)
    set(header_cpp "${CMAKE_CURRENT_BINARY_DIR}/self_contained_headers/${header_id}.cpp")
    configure_file(self_contained_header.cpp.in "${header_cpp}" @ONLY)
    list(APPEND rerun_sdk_self_contained_headers_SRC "${header_cpp}")
endforeach()

add_library(rerun_sdk_self_contained_headers OBJECT ${rerun_sdk_self_contained_headers_SRC})

if(MSVC)
    target_compile_options(rerun_sdk_self_contained_headers PRIVATE "/MP")
endif()

# Ask libc++ to drop the transitive includes it keeps for backwards compatibility.
target_compile_definitions(rerun_sdk_self_contained_headers PRIVATE _LIBCPP_REMOVE_TRANSITIVE_INCLUDES)
target_link_libraries(rerun_sdk_self_contained_headers PRIVATE rerun_sdk rerun_arrow_target)
add_dependencies(rerun_sdk_tests rerun_sdk_self_contained_headers)
