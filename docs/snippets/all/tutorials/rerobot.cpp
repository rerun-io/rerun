// The `re`robot example from the Log tutorial.

#include <array>
#include <iostream>
#include <vector>

#include <ixwebsocket/IXNetSystem.h>
#include <ixwebsocket/IXWebSocketServer.h>
#include <nlohmann/json.hpp>
#include <rerun.hpp>

int main(int argc, char* argv[]) {
    const auto rec = rerun::RecordingStream("rerun_example_rerobot");
    rec.spawn().exit_on_failure();

    static constexpr std::array<const char*, 6> JOINT_NAMES =
        {"j1", "j2", "j3", "j4", "j5", "j6"};

    // region: series_lines
    rec.log_static(
        "joints",
        rerun::SeriesLines().with_names(JOINT_NAMES).with_widths(2.0f)
    );
    // endregion: series_lines

    // clang-format off
    // region: load_urdf
    rec.log_file_from_path("rerobot.urdf", "", true);

    // The C++ SDK has no URDF parser, so the moving joints of
    // `rerobot.urdf` are copied here by hand.
    struct UrdfJoint {
        const char* name;
        const char* parent_link;
        const char* child_link;
        rerun::Vec3D origin;
        rerun::Vec3D axis;
    };

    static const std::array<UrdfJoint, 8> URDF_JOINTS = {{
        {"j1", "pedestal_link", "shoulder_yaw_link",
         {0.0f, 0.0f, 0.6f}, {0.0f, 0.0f, 1.0f}},
        {"j2", "shoulder_yaw_link", "shoulder_pitch_link",
         {0.0f, 0.0f, 0.45f}, {1.0f, 0.0f, 0.0f}},
        {"j3", "shoulder_pitch_link", "elbow_link",
         {0.0f, 0.0f, 2.1f}, {1.0f, 0.0f, 0.0f}},
        {"j4", "elbow_link", "wrist_roll_link",
         {0.0f, 0.0f, 1.8f}, {0.0f, 0.0f, 1.0f}},
        {"j5", "wrist_roll_link", "wrist_pitch_link",
         {0.0f, 0.0f, 0.4f}, {1.0f, 0.0f, 0.0f}},
        {"j6", "wrist_pitch_link", "tool_flange_link",
         {0.0f, 0.0f, 0.32f}, {0.0f, 0.0f, 1.0f}},
        {"left_finger_joint", "tool_flange_link", "left_finger_link",
         {-0.2f, 0.0f, 0.43f}, {0.0f, -1.0f, 0.0f}},
        {"right_finger_joint", "tool_flange_link", "right_finger_link",
         {0.2f, 0.0f, 0.43f}, {0.0f, -1.0f, 0.0f}},
    }};
    // endregion: load_urdf
    // clang-format on

    ix::initNetSystem();
    ix::WebSocketServer server(9877, "127.0.0.1");
    server.setOnClientMessageCallback(
        [&rec](auto, auto&, const ix::WebSocketMessagePtr& message) {
            if (message->type != ix::WebSocketMessageType::Message) {
                return;
            }
            const auto obs = nlohmann::json::parse(message->str);
            if (obs["type"] != "obs") {
                return;
            }

            // region: time
            rec.set_time_duration_secs("robot_time", obs["t"].get<double>());
            // endregion: time

            std::vector<double> joints;
            for (const auto* name : JOINT_NAMES) {
                joints.push_back(obs["joints"][name].get<double>());
            }
            rec.log("joints", rerun::Scalars(joints));

            // region: gripper_scalars
            const auto jaw_angle = obs["gripper"]["jaw_angle"].get<double>();
            rec.log(
                "gripper/grip",
                rerun::Scalars(obs["gripper"]["grip"].get<double>())
            );
            rec.log("gripper/jaw_angle", rerun::Scalars(jaw_angle));
            // endregion: gripper_scalars

            // region: animate_urdf
            auto angles = obs["joints"];
            angles["left_finger_joint"] = jaw_angle;
            angles["right_finger_joint"] = -jaw_angle;
            for (const auto& joint : URDF_JOINTS) {
                rec.log(
                    "transforms",
                    rerun::Transform3D::from_translation_rotation(
                        joint.origin,
                        rerun::RotationAxisAngle(
                            joint.axis,
                            rerun::Angle::radians(angles[joint.name].get<float>(
                            ))
                        )
                    )
                        .with_parent_frame(joint.parent_link)
                        .with_child_frame(joint.child_link)
                );
            }
            // endregion: animate_urdf
        }
    );
    if (const auto [ok, error] = server.listen(); !ok) {
        std::cerr << "Failed to listen on port 9877: " << error << std::endl;
        return 1;
    }
    server.start();
    std::cout << "Open https://rerun.com/?stream=9877 to start streaming."
              << std::endl;
    server.wait();
}
