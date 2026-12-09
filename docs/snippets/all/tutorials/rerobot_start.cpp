// Starting point of the Log tutorial: plot the joint angles of `re`robot.

// region: imports
#include <array>
#include <iostream>
#include <vector>

#include <ixwebsocket/IXNetSystem.h>
#include <ixwebsocket/IXWebSocketServer.h>
#include <nlohmann/json.hpp>
#include <rerun.hpp>

// endregion: imports

int main(int argc, char* argv[]) {
    // region: init
    const auto rec = rerun::RecordingStream("rerun_example_rerobot");
    rec.spawn().exit_on_failure();
    // endregion: init

    // region: server
    static constexpr std::array<const char*, 6> JOINT_NAMES =
        {"j1", "j2", "j3", "j4", "j5", "j6"};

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

            std::vector<double> joints;
            for (const auto* name : JOINT_NAMES) {
                joints.push_back(obs["joints"][name].get<double>());
            }
            rec.log("joints", rerun::Scalars(joints));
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
    // endregion: server
}
