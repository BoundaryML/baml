include(FetchContent)

if(NOT DEFINED CMAKE_CXX_STANDARD)
  set(CMAKE_CXX_STANDARD 17)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)

set(protobuf_BUILD_TESTS OFF)
set(protobuf_BUILD_PROTOC_BINARIES OFF)
set(protobuf_BUILD_LIBUPB OFF)
set(protobuf_INSTALL OFF)
set(protobuf_FORCE_FETCH_DEPENDENCIES ON)
set(protobuf_MSVC_STATIC_RUNTIME OFF)

FetchContent_Declare(protobuf
  GIT_REPOSITORY https://github.com/protocolbuffers/protobuf.git
  GIT_TAG v31.1
  GIT_SHALLOW TRUE)
FetchContent_MakeAvailable(protobuf)
