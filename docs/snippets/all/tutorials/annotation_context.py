import rerun as rr

rr.init("rerun_example_annotation_context_connections", spawn=True)

# Annotation context with two labeled classes, one of which defines a color.
rr.log(
    "masks",  # Applies to all entities below "masks".
    rr.AnnotationContext(
        [
            rr.AnnotationInfo(id=0, label="Background"),
            rr.AnnotationInfo(id=1, label="Person", color=(255, 0, 0)),
        ],
    ),
    static=True,
)

# Annotation context with simple keypoints & keypoint connections.
rr.log(
    "detections",  # Applies to all entities below "detections".
    rr.AnnotationContext(
        [
            rr.ClassDescription(
                info=rr.AnnotationInfo(0, label="Snake"),
                keypoint_annotations=[
                    rr.AnnotationInfo(id=i, color=(0, 28 * i, 0))
                    for i in range(10)
                ],
                keypoint_connections=[(i, i + 1) for i in range(9)],
            ),
        ],
    ),
    static=True,
)
