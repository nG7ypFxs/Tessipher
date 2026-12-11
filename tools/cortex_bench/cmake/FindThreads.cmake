# No OS threads exist in this guest; satisfy ZXing's unconditional link interface.
set(Threads_FOUND TRUE)
if(NOT TARGET Threads::Threads)
  add_library(Threads::Threads INTERFACE IMPORTED)
endif()
