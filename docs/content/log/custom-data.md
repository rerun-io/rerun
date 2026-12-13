---
title: Custom data and types
order: 250
description: Log data that has no built-in Rerun type, pass your own classes to the logging API, and log C++ containers without copying
---

This page shows how to log data that has no built-in Rerun type, how to pass your own classes to the logging API, and how to log C++ containers without copying them.

## Send custom data

Rerun comes with many pre-built [Types](../reference/types.md) that you can use out of the box. As long as your own data can be decomposed into Rerun [components](../reference/types/components.md) or can be serialized with [Apache Arrow](https://arrow.apache.org/), you can log it directly without needing to recompile Rerun.

For Python and Rust we have a helper for this, `AnyValues` ([Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.AnyValues), [Rust](https://docs.rs/rerun/latest/rerun/struct.AnyValues.html)), allowing you to easily attach custom values to any entity.
For C++ a similar thing can be accomplished without the helpers.

snippet: tutorials/any_values

If your values should be grouped together, and that grouping isn't referred to from many places that need to stay aligned, use `DynamicArchetype` ([Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.DynamicArchetype), [Rust](https://docs.rs/rerun/latest/rerun/struct.DynamicArchetype.html)).
It stores the values under an archetype name of your choice, see [No built-in archetype fits](../data-model/components-and-archetypes.md#no-built-in-archetype-fits) for how that names the columns.
The values can be flat arrays or Arrow `StructArray`s, see [Select nested fields](../visualize/component-mappings.md#select-nested-fields) for an example.

snippet: tutorials/dynamic_archetype

### Remapping to a Rerun archetype

Let's start with a simple example where you have your own point cloud class that is perfectly representable as a Rerun archetype.

If your class implements `as_component_batches()`, the function of the `AsComponents` [Python protocol](https://ref.rerun.io/docs/python/stable/rerun/#rerun.AsComponents) or [Rust trait](https://docs.rs/rerun/latest/rerun/trait.AsComponents.html), you can pass it directly to `rr.log`.
The simplest possible way is to use the matching Rerun archetype’s `as_component_batches` method.

snippet: tutorials/remap_to_archetype[labeled_points]

Then pass it to `rr.log` like any archetype:

snippet: tutorials/remap_to_archetype[log]

### Custom archetypes and components

You can also define and log your own custom archetypes and components completely from user code.
In this example we extend the Rerun Points3D archetype with a custom confidence component and user-defined archetype:

snippet: tutorials/custom_data

This is what it looks like in the dataframe view:

<picture>
  <img src="https://static.rerun.io/custom_data_dataframe/a4506c41a0aeecfc65098382e16e5d719a14df0c/full.png" alt="Dataframe view with Points3D positions and user.CustomPoints3D confidences columns for two custom point cloud entities">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/custom_data_dataframe/a4506c41a0aeecfc65098382e16e5d719a14df0c/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/custom_data_dataframe/a4506c41a0aeecfc65098382e16e5d719a14df0c/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/custom_data_dataframe/a4506c41a0aeecfc65098382e16e5d719a14df0c/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/custom_data_dataframe/a4506c41a0aeecfc65098382e16e5d719a14df0c/1200w.png">
</picture>

The point clouds still show up in a 3D view, because `CustomPoints3D` also logs the components of the built-in `Points3D`.

### Updating custom user-defined values over time, in a single operation

[User-defined data](#send-custom-data) can also benefit from the [column-oriented APIs](send-data.md#send-entire-columns-at-once).
Row by row with `log`:

snippet: howto/any_values_row_updates

The same data as columns with `send_columns`:

snippet: howto/any_values_column_updates

### Creating/augmenting visualizations from custom data

To show custom data in a view, see [component mappings](../visualize/component-mappings.md), or [plot any scalar](../reference/types/views/time_series_view.md#plot-any-scalar) for the common case of plotting.
The Viewer does not support complex mappings, e.g. from scalars to colors.
To reshape data like this, apply [Lenses](../convert/lenses.md) in the SDK before the data reaches the Viewer.

## Log custom C++ types without copying

In C++, every archetype field takes a [`rerun::Collection`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1Collection.html).
A collection either _borrows_ your data or _owns_ it.

### Borrowed vs owned data

- **Borrowed:** the collection only stores a pointer and a length.
  The data must stay alive and unchanged for as long as the collection (or the archetype that holds it) exists.
  When you create the archetype inside the `log` call, this means until `log` returns.
- **Owned:** the data is moved or copied into the collection, so it can outlive your source.

The built-in adapters follow this rule for `std::vector<T>` of a Rerun type:
an lvalue is borrowed, a temporary (or `std::move`d vector) is owned.
Containers of other types are converted with a copy.

```cpp
std::vector<rerun::Position3D> points = make_points();
rec.log("borrowed", rerun::Points3D(points));            // No copy: `points` outlives the call.
rec.log("owned", rerun::Points3D(std::move(points)));    // Moved into the collection.
```

You can also be explicit with `rerun::Collection<T>::borrow(ptr, count)` (or the shorthand `rerun::borrow(ptr, count)`) and `rerun::Collection<T>::take_ownership(std::move(vec))`.

### OpenCV images

Borrow the pixel buffer of a `cv::Mat` directly:

```cpp
cv::Mat img = cv::imread("image.png", cv::IMREAD_COLOR);  // 8-bit BGR

rec.log(
    "image",
    rerun::Image(
        rerun::borrow(img.data, img.total() * img.elemSize()),
        rerun::WidthHeight(static_cast<uint32_t>(img.cols), static_cast<uint32_t>(img.rows)),
        rerun::ColorModel::BGR
    )
);
```

The `cv::Mat` must be continuous in memory (`img.isContinuous()`).
Clone it first if it is a view into a larger image.

### Eigen

`Eigen::Vector3f` has the same memory layout as `rerun::Position3D` (three `float`s), so you can borrow it.
A `3×N` column-major `Eigen::Matrix3Xf` stores its points the same way:

```cpp
Eigen::Matrix3Xf points = …;  // One point per column.

rec.log(
    "points",
    rerun::Points3D(rerun::Collection<rerun::Position3D>::borrow(
        static_cast<const void*>(points.data()),
        static_cast<size_t>(points.cols())
    ))
);
```

`Collection::borrow(const T*, …)` checks at compile time that `T` has the same size as the Rerun type and no stricter alignment.
The `void*` overload skips these checks, so only use it when you know the layout matches.

For transforms, `rerun::Vec3D` and `rerun::Mat3x3` (column-major, like Eigen) can be built from a pointer:

```cpp
Eigen::Vector3f translation = …;
Eigen::Matrix3f rotation = …;
rec.log("camera", rerun::Transform3D(rerun::Vec3D(translation.data()), rerun::Mat3x3(rotation.data())));
```

### Your own types: `CollectionAdapter`

To log your own container type directly, specialize `rerun::CollectionAdapter<TElement, TContainer>`:

```cpp
template <>
struct rerun::CollectionAdapter<rerun::Position3D, MyContainer<MyVec3>> {
    // Non-temporary: borrow binary-compatible data, no copy.
    Collection<rerun::Position3D> operator()(const MyContainer<MyVec3>& container) {
        return Collection<rerun::Position3D>::borrow(container.data, container.size);
    }

    // Temporary: the pointer would dangle, so copy.
    Collection<rerun::Position3D> operator()(MyContainer<MyVec3>&& container) {
        std::vector<rerun::Position3D> components(container.size);
        for (size_t i = 0; i < container.size; ++i) {
            components[i] = rerun::Position3D(container.data[i].x, container.data[i].y, container.data[i].z);
        }
        return Collection<rerun::Position3D>::take_ownership(std::move(components));
    }
};

// Now this works:
rec.log("my_points", rerun::Points3D(my_points));
```

Always implement the `&&` overload.
Without it, a temporary can bind to the `const&` overload, and the collection borrows memory that is freed before it is used.

### C++ type adapter examples

- [Custom collection adapter](https://github.com/rerun-io/rerun/tree/latest/examples/cpp/custom_collection_adapter)
- [Eigen and OpenCV](https://github.com/rerun-io/cpp-example-opencv-eigen)
- [🌊 C++ `CollectionAdapter` reference](https://ref.rerun.io/docs/cpp/stable/structrerun_1_1CollectionAdapter.html)
