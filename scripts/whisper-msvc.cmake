if(MSVC)
    add_compile_options("$<$<CONFIG:Release>:/O2>")
endif()
