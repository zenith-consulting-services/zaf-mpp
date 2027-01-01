// Part of zaf-mpp (LGPL-2.1-or-later). Reads a schedule in batches, in C++17.
//
//   cargo build --release
//   c++ -std=c++17 -Iinclude examples/cpp/schedule.cpp -Ltarget/release \
//       -lzaf_mpp -Wl,-rpath,target/release -o schedule
//   ./schedule schedule.xer

#include <fstream>
#include <iostream>
#include <iterator>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>

#include "zaf_mpp.h"

// A schedule that is read in batches. Frees the stream and every text.
class Schedule {
public:
    explicit Schedule(const std::vector<std::uint8_t>& file, std::uint32_t flags = 0)
        : stream_(zaf_mpp_stream_open(file.data(), file.size(), flags)) {}

    // The next batch, null after the last. Throws if the file cannot be read.
    // It is valid until the next call.
    const char* next() {
        text_.reset(zaf_mpp_stream_next(stream_.get()));
        if (text_ && std::string_view(text_.get()).rfind("{\"error\":", 0) == 0)
            throw std::runtime_error(text_.get());
        return text_.get();
    }

private:
    struct Close {
        void operator()(zaf_mpp_stream* stream) const { zaf_mpp_stream_close(stream); }
    };
    struct Free {
        void operator()(char* text) const { zaf_mpp_free_string(text); }
    };
    std::unique_ptr<zaf_mpp_stream, Close> stream_;
    std::unique_ptr<char, Free> text_;
};

// A real program would read each batch with a JSON library, such as
// nlohmann/json or simdjson. To need none, this example only looks for keys.
// That is safe for these few: a quote inside a JSON string is always written
// as \", so "title": with its quotes can only be a key. And of all that a task
// holds, only the task itself has an "id", which comes just before its "name".
//
// Moves `json` to what follows `key`, or makes it empty.
bool skip_past(std::string_view& json, std::string_view key) {
    const auto at = json.find(key);
    json.remove_prefix(at == json.npos ? json.size() : at + key.size());
    return at != json.npos;
}

// A JSON string, or "(no name)" for null. Of the escapes it knows \" and \\,
// and leaves others as they are.
std::string string_at(std::string_view json) {
    if (json.empty() || json[0] != '"') return "(no name)";
    std::string value;
    for (std::size_t i = 1; i < json.size() && json[i] != '"'; i++) {
        if (json[i] == '\\' && (json[i + 1] == '"' || json[i + 1] == '\\')) i++;
        value += json[i];
    }
    return value;
}

int main(int argc, char** argv) try {
    if (argc != 2) throw std::runtime_error("usage: schedule SCHEDULE");
    if (zaf_mpp_abi_version() != ZAF_MPP_ABI_VERSION)
        throw std::runtime_error("the library has another interface version");
    std::ifstream file(argv[1], std::ios::binary);
    if (!file) throw std::runtime_error("cannot read the file");
    const std::vector<std::uint8_t> bytes{std::istreambuf_iterator<char>(file), {}};

    // Flags 0: every field is there, so each task has its "name".
    Schedule schedule(bytes);
    unsigned long tasks = 0, printed = 0;
    bool first = true;
    while (const char* batch = schedule.next()) {
        if (first) {
            // Only the first batch has the counts and the properties.
            std::string_view json = batch;
            if (skip_past(json, "\"counts\":") && skip_past(json, "\"tasks\":"))
                tasks = std::stoul(std::string(json.substr(0, 20)));
            skip_past(json, "\"title\":");
            std::cout << "Project: " << string_at(json) << '\n';
            first = false;
        }
        std::string_view json = batch;
        skip_past(json, "\"tasks\":[");
        while (printed < 5 && printed < tasks && skip_past(json, "\"id\":")) {
            std::cout << std::stol(std::string(json.substr(0, 20))) << ": ";
            skip_past(json, "\"name\":");
            std::cout << string_at(json) << '\n';
            printed++;
        }
    }
    std::cout << "Tasks: " << tasks << '\n';
} catch (const std::exception& error) {
    std::cerr << error.what() << '\n';
    return 1;
}
