# SPDX-License-Identifier: ISC
# Supply the installed transport's backend, using the same build configuration.
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
set(ASTRIAL_ENABLE_USB "${TEST_USB}" CACHE STRING "" FORCE)
set(ASTRIAL_ENABLE_IPO OFF CACHE BOOL "")
add_subdirectory("${WIRELINK_ASTRIAL_SOURCE_DIR}" backend EXCLUDE_FROM_ALL)
