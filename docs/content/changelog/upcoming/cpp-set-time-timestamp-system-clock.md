---
title: C++ timestamps only take system_clock
hidden: true
type: breaking
---

### C++ timestamps only take `std::chrono::system_clock`

`RecordingStream::set_time_timestamp` and `TimeColumn::from_time_points` now only take time points of `std::chrono::system_clock`, at any precision, such as `std::chrono::sys_seconds`.
They used to take a time point of any clock (at that clock's default precision), but only `system_clock` counts from the Unix epoch, so a `steady_clock` time point showed up as a date in 1970.
Passing another clock is now a compile error.
This includes `std::chrono::high_resolution_clock` with libc++ and MSVC, where it is an alias of `steady_clock`.

Before:

```cpp
rec.set_time_timestamp("time", std::chrono::steady_clock::now());
```

After, log the time since a start point as a duration:

```cpp
const auto start = std::chrono::steady_clock::now();
// …
rec.set_time_duration("time", std::chrono::steady_clock::now() - start);
```

This makes `time` a duration timeline instead of a timestamp timeline.
If your own clock counts from the Unix epoch, pass its time with `set_time_timestamp_nanos_since_epoch`.
