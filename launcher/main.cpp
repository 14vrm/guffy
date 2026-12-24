#include "imgui.h"
#include "imgui_impl_sdl2.h"
#include "imgui_impl_sdlrenderer2.h"
#include "imgui_stdlib.h"
#include <SDL.h>
#include <algorithm>
#include <array>
#include <fcntl.h>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <map>
#include <png.h>
#include <sstream>
#include <string>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <vector>
namespace fs = std::filesystem;
using namespace ImGui;
using std::string;
using Config = std::array<string, 12>;
using Overrides = std::map<string, string>;
struct Option {
  string key, label, about;
  bool experimental;
  std::vector<string> choices;
  std::array<string, 6> preset;
};
#include "catalog.h"
static const std::array<string, 6> profiles = {
    "Series S", "Series X", "PS5", "PS5 Pro", "Low-end", "Max quality"};
extern "C" char *guffy_settings(const char *, const char *);
extern "C" void guffy_free(char *);
static fs::path settingsPath(const Config &c) {
  if (c[1].empty())
    return {};
  std::ifstream xml(fs::path(c[1]) / "MicrosoftGame.Config");
  string line;
  while (std::getline(xml, line)) {
    auto at = line.find("<TitleId>");
    if (at == string::npos)
      continue;
    at += 9;
    auto id = line.substr(at, line.find("</TitleId>", at) - at);
    if (id.size() != 8 ||
        id.find_first_not_of("0123456789abcdefABCDEF") != string::npos)
      break;
    for (auto &ch : id)
      ch = std::toupper(static_cast<unsigned char>(ch));
    fs::path root = c[2].empty()
                        ? fs::path(c[0]) / "prefix/pfx/drive_c/users/steamuser/"
                                           "AppData/Local/victory/data"
                        : fs::path(c[2]);
    return root / id / "settings.ini";
  }
  return {};
}
static string value(const Overrides &values, const string &key) {
  auto i = values.find(key);
  return i == values.end() ? "default" : i->second;
}
static bool matches(const Overrides &values, size_t n) {
  for (auto &o : catalog)
    if (!o.preset[n].empty() && value(values, o.key) != o.preset[n])
      return false;
  return true;
}
static void applyProfile(Overrides &values, size_t n) {
  for (auto &o : catalog)
    if (!o.preset[n].empty())
      values[o.key] = o.preset[n];
}
static const auto black = IM_COL32(24, 23, 24, 255),
                  white = IM_COL32(251, 250, 251, 255),
                  muted = IM_COL32(187, 182, 185, 255),
                  gold = IM_COL32(255, 187, 62, 255);
static float k;
static ImFont *normal, *hero;
static ImVec2 xy(float x, float y) { return {x * k, y * k}; }
static ImVec4 color(ImU32 c) { return ColorConvertU32ToFloat4(c); }
static void label(float x, float y, float size, const string &text,
                  ImU32 c = black, float width = 1600) {
  auto *f = size >= 50 ? hero : normal;
  auto measured = f->CalcTextSizeA(size, 1e6, 0, text.c_str()).x;
  GetWindowDrawList()->AddText(
      f, k * size * std::min(1.f, width / std::max(1.f, measured)),
      ImVec2(GetWindowPos().x + x * k, GetWindowPos().y + y * k), c,
      text.c_str());
}
static bool button(float x, float y, float w, float h, const char *s, ImU32 bg,
                   ImU32 fg) {
  SetCursorPos(xy(x, y));
  PushStyleColor(ImGuiCol_Button, bg);
  PushStyleColor(ImGuiCol_ButtonHovered, fg == black
                                             ? IM_COL32(255, 241, 215, 210)
                                             : IM_COL32(72, 64, 73, 255));
  PushStyleColor(ImGuiCol_ButtonActive,
                 fg == black ? gold : IM_COL32(87, 66, 90, 255));
  PushStyleColor(ImGuiCol_Text, fg);
  bool pressed = Button(s, xy(w, h));
  PopStyleColor(4);
  return pressed;
}
static void store(const fs::path &path, const string &value) {
  fs::create_directories(path.parent_path());
  auto temp = path.string() + ".new." + std::to_string(getpid());
  std::ofstream out;
  out.exceptions(std::ios::badbit | std::ios::failbit);
  out.open(temp);
  out << value;
  out.close();
  fs::rename(temp, path);
}
static string lastline(const fs::path &path) {
  std::ifstream in(path, std::ios::ate);
  if (!in)
    return {};
  in.seekg(std::max<std::streamoff>(0, std::streamoff(in.tellg()) - 4096));
  string line, last;
  while (std::getline(in, line))
    if (!line.empty())
      last = line;
  return last.substr(0, 180);
}
struct App {
  fs::path home = getenv("HOME"), location = home / ".config/guffy/location";
  Config cfg = {}, edit = {};
  bool ready = false, settings = false, failed = false;
  int page = 0, offset = 0;
  int setupReason = 0;
  bool customOnly = false;
  Overrides saved, draft;
  string search;
  pid_t pid = 0;
  string job, message;
  fs::path log;
  App() {
    std::ifstream loc(location);
    if (!std::getline(loc, cfg[0]) || cfg[0].empty() || cfg[0][0] != '/')
      cfg[0] = (home / ".guffy").string();
    std::ifstream in(fs::path(cfg[0]) / "launcher.conf");
    for (int i = 1; i < 12; i++)
      if (!std::getline(in, cfg[i]))
        cfg[i] = "";
    if (cfg[10] != "series-x")
      cfg[10] = "series-s";
    if (cfg[1].empty() && getenv("VICTORY_GAME_DIR")) {
      string game = getenv("VICTORY_GAME_DIR");
      if (game.rfind("Z:", 0) == 0)
        game.erase(0, 2);
      std::replace(game.begin(), game.end(), '\\', '/');
      cfg[1] = game;
    }
    if (cfg[5].empty())
      cfg[5] = "1920x1080";
    for (int i = 6; i < 12; i++)
      if (cfg[i].empty())
        cfg[i] = "Default";
    log = fs::path(cfg[0]) / "launcher.log";
    if (!cfg[1].empty())
      run("check");
  }
  fs::path shared;
  bool readable = false;
  static constexpr const char *quick[] = {"frame_rate", "upscaler",
                                          "display_mode"};
  void loadShared() {
    shared = settingsPath(edit);
    saved.clear();
    draft.clear();
    for (int i = 0; i < 3; i++)
      original[i] = edit[6 + i] = "default";
    readable = false;
    if (!shared.empty()) {
      char *data = guffy_settings(shared.c_str(), "");
      if (!data) {
        message = "Cannot read settings.ini. Check file permissions.";
        return;
      }
      readable = true;
      std::istringstream input(data);
      guffy_free(data);
      string line;
      while (std::getline(input, line)) {
        auto eq = line.find('=');
        auto key = line.substr(0, eq), v = line.substr(eq + 1);
        if (v == "default")
          saved.erase(key);
        else
          saved[key] = v;
      }
    }
    for (int i = 0; i < 3; i++) {
      original[i] = edit[i + 6] = value(saved, quick[i]);
      saved.erase(quick[i]);
    }
    for (auto it = saved.begin(); it != saved.end();) {
      if (std::none_of(catalog.begin(), catalog.end(),
                       [&](auto &o) { return o.key == it->first; }))
        it = saved.erase(it);
      else
        ++it;
    }
    draft = saved;
    refreshProfile();
  }
  void refreshProfile() {
    for (size_t i = 0; i < profiles.size(); i++)
      if (edit[11] == profiles[i] && matches(draft, i))
        return;
    edit[11] = draft.empty() ? "Game default" : "Custom";
    for (size_t i = 0; i < profiles.size(); i++)
      if (matches(draft, i)) {
        edit[11] = profiles[i];
        break;
      }
  }
  bool saveShared() {
    if (settingsPath(edit) != shared) {
      loadShared();
      message =
          "Data folder changed. Review its graphics settings and save again.";
      return false;
    }
    string delta;
    for (auto &o : catalog)
      if (value(saved, o.key) != value(draft, o.key))
        delta += o.key + "=" + value(draft, o.key) + "\n";
    for (int i = 0; i < 3; i++)
      if (edit[6 + i] != original[i])
        delta += string(quick[i]) + "=" + edit[i + 6] + "\n";
    if (delta.empty())
      return true;
    char *result =
        readable ? guffy_settings(shared.c_str(), delta.c_str()) : nullptr;
    if (!result) {
      message =
          "Cannot save settings.ini. Check the game folder and write access.";
      return false;
    }
    guffy_free(result);
    return true;
  }
  std::array<string, 3> original;
  void open(int tab) {
    edit = cfg;

    search.clear();
    customOnly = false;
    offset = 0;
    settings = true;
    page = tab;
    message.clear();
    loadShared();
  }
  void save() {
    for (int i = 0; i < 5; i++)
      if ((i == 0 && edit[i].empty()) ||
          (!edit[i].empty() &&
           (edit[i][0] != '/' ||
            edit[i].find_first_of("\r\n:") != string::npos))) {
        message = "Use absolute Linux paths without colons or line breaks.";
        return;
      }
    std::error_code ec;
    if (!fs::is_regular_file(fs::path(edit[1]) / "game_scarlett_master.exe",
                             ec) ||
        !fs::is_regular_file(fs::path(edit[1]) / "shaders.rpf", ec)) {
      page = 0;
      message =
          "Choose the folder with game_scarlett_master.exe and shaders.rpf.";
      return;
    }
    if (!edit[2].empty() && !fs::is_directory(edit[2], ec)) {
      page = 3;
      message = "Select an existing folder or leave this field empty.";
      return;
    }
    if (!edit[3].empty() &&
        !fs::is_regular_file(fs::path(edit[3]) / "proton", ec)) {
      page = 0;
      message = "Choose the folder containing proton, or leave it empty.";
      return;
    }
    if (!edit[4].empty() && !fs::is_regular_file(edit[4], ec)) {
      page = 0;
      message = "Choose a RADV manifest file or leave it empty.";
      return;
    }
    if (edit[0] == "/" || edit[0] == edit[1]) {
      message = "Choose a separate launcher directory.";
      return;
    }
    string data;
    for (int i = 1; i < 12; i++)
      data += (i >= 6 && i <= 8 ? string("Shared") : edit[i]) + "\n";
    if (settingsPath(edit) != shared && draft == saved &&
        std::equal(original.begin(), original.end(), edit.begin() + 6))
      loadShared();
    if (!saveShared())
      return;
    try {
      store(fs::path(edit[0]) / "launcher.conf", data);
      store(location, edit[0] + "\n");
    } catch (const std::exception &) {
      message = "Cannot save here. Choose a writable directory.";
      return;
    }
    cfg = edit;
    saved = draft;
    log = fs::path(cfg[0]) / "launcher.log";
    settings = false;
    ready = false;
    failed = false;
    message.clear();
    run("check");
  }
  void run(string name) {
    if (pid)
      return;
    job = name;
    failed = false;
    message.clear();
    std::vector<const char *> args = {"bash", "launcher/session.sh",
                                      job.c_str()};
    for (int i = 0; i <= 10; i++)
      args.push_back(cfg[i].c_str());

    args.push_back(nullptr);
    pid = fork();
    if (pid == 0) {
      int fd = open_log();
      if (fd < 0)
        _exit(126);
      dup2(fd, 1);
      dup2(fd, 2);
      close(fd);
      execvp("bash", const_cast<char **>(args.data()));
      _exit(127);
    }
    if (pid < 0) {
      pid = 0;
      failed = true;
      message = "Could not start a process.";
    }
  }
  int open_log() {
    return ::open(job == "check" ? "/dev/null" : log.c_str(),
                  O_CREAT | O_WRONLY | O_TRUNC | O_NOFOLLOW, 0600);
  }
  void poll() {
    int status;
    if (!pid || waitpid(pid, &status, WNOHANG) != pid)
      return;
    pid = 0;
    if (job == "check" || job == "setup" ||
        (WIFEXITED(status) && WEXITSTATUS(status) == 42))
      setupReason = WIFEXITED(status) ? WEXITSTATUS(status) : 1;
    bool ok = WIFEXITED(status) && WEXITSTATUS(status) == 0;
    if (setupReason == 42 || job != "play" ||
        !fs::exists(fs::path(cfg[0]) / "runtime/ready"))
      ready = ok;
    failed = !ok && job != "check";
    if (failed)
      message = lastline(log);
    if (failed && message.empty())
      message = "Check your installation directory and launcher.log.";
  }
  void field(int id, float y, const char *name, const char *hint) {
    label(320, y, 19, name, white);
    PushID(id);
    SetCursorPos(xy(320, y + 27));
    SetNextItemWidth(650 * k);
    InputTextWithHint("##path", hint, &edit[id]);
    if (button(984, y + 27, 144, 44, "Browse", IM_COL32(55, 54, 55, 255),
               white)) {
      string picker = fs::exists("/.flatpak-info")
                          ? "flatpak-spawn --host --directory=/ "
                          : "";
      picker += id == 4 ? "zenity --file-selection --file-filter='*.json'"
                        : "zenity --file-selection --directory";
      auto file = popen(picker.c_str(), "r");
      if (file) {
        char path[4096];
        if (fgets(path, sizeof path, file)) {
          edit[id] = string(path, strcspn(path, "\r\n"));
          message.clear();
        }
        if (pclose(file) == 127 * 256)
          message = "Install Zenity to browse, or enter a path.";
      }
    }
    PopID();
  }
  void
  choice(int id, float y, const char *name,
         std::initializer_list<std::pair<const char *, const char *>> values) {
    label(320, y + 10, 22, name, white);
    string preview = edit[id];
    for (auto [v, title] : values)
      if (edit[id] == v)
        preview = title;
    SetCursorPos(xy(770, y));
    SetNextItemWidth(378 * k);
    PushID(id);
    if (BeginCombo("##choice", preview.c_str())) {
      for (auto [v, title] : values)
        if (Selectable(title, edit[id] == v, 0, xy(0, 39)))
          edit[id] = v;
      EndCombo();
    }
    PopID();
  }
  void advanced() {
    SetCursorPos(xy(320, 86));
    SetNextItemWidth(554 * k);
    if (InputTextWithHint("##search", "Search graphics settings", &search))
      offset = 0;
    if (button(888, 86, 240, 46, customOnly ? "Show all" : "Overrides only",
               customOnly ? gold : 0, customOnly ? black : white)) {
      customOnly = !customOnly;
      offset = 0;
    }
    std::vector<const Option *> rows;
    ImGuiTextFilter filter(search.c_str());
    for (auto &o : catalog)
      if ((!customOnly || draft.count(o.key)) &&
          (filter.PassFilter(o.label.c_str()) ||
           filter.PassFilter(o.key.c_str())))
        rows.push_back(&o);
    constexpr int count = 5;
    int last = rows.empty() ? 0 : (int(rows.size() - 1) / count) * count;
    if (!IsPopupOpen(nullptr, ImGuiPopupFlags_AnyPopup)) {
      if (GetIO().MouseWheel < 0)
        offset += count;
      if (GetIO().MouseWheel > 0)
        offset -= count;
    }
    offset = std::clamp(offset, 0, last);
    if (rows.empty())
      label(320, 200, 23, "No matching settings", muted);
    for (int n = offset; n < int(rows.size()) && n < offset + count; n++) {
      const auto &o = *rows[n];
      float y = 149 + 63 * (n - offset);
      string hint = "Game default";
      auto it = draft.find(o.key);
      bool changed = it != draft.end();
      label(320, y + 3, 22, o.label, changed ? gold : white, 452);
      label(320, y + 31, 16,
            o.experimental ? "Experimental   ·   Verify in game" : "", muted);
      SetCursorPos(xy(320, y));
      PushID(o.key.c_str());
      InvisibleButton("help", xy(450, 51));
      if (IsItemHovered() || IsItemActive()) {
        BeginTooltip();
        PushTextWrapPos(490 * k);
        TextUnformatted(o.about.c_str());
        PopTextWrapPos();
        EndTooltip();
      }
      SetCursorPos(xy(782, y));
      SetNextItemWidth(346 * k);
      if (BeginCombo("##value", changed ? it->second.c_str() : hint.c_str())) {
        if (Selectable(hint.c_str(), !changed, 0, xy(0, 42)))
          draft.erase(o.key);
        for (auto &v : o.choices)
          if (Selectable(v.c_str(), draft.count(o.key) && draft.at(o.key) == v,
                         0, xy(0, 42)))
            draft[o.key] = v;
        EndCombo();
      }
      PopID();
    }
    label(320, 485, 19,
          std::to_string(rows.size()) + " settings    /    Page " +
              std::to_string(offset / count + 1) + " of " +
              std::to_string(last / count + 1),
          muted);
    BeginDisabled(offset == 0);
    if (button(786, 474, 166, 45, "Previous", 0, white))
      offset -= count;
    EndDisabled();
    BeginDisabled(offset >= last);
    if (button(962, 474, 166, 45, "Next", 0, white))
      offset += count;
    EndDisabled();
  }
  void options(float width, float height) {
    float x = (width - 1160) / 2, y = (height - 650) / 2;
    SetNextWindowPos(xy(x, y));
    SetNextWindowSize(xy(1160, 650));
    PushStyleColor(ImGuiCol_WindowBg, IM_COL32(27, 26, 27, 255));
    Begin("Settings", nullptr,
          ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove |
              ImGuiWindowFlags_NoSavedSettings);
    // Drawing helpers take screen coordinates. Align static labels with the
    // window.
    auto text = [&](float a, float b, float size, string s, ImU32 c) {
      label(a, b, size, s, c);
    };
    text(35, 30, 34, "Settings", white);
    text(968, 38, 19, "Esc to go back", muted);
    int i = 0;
    for (auto title :
         {"Game files", "Display", "Graphics", "Local saves", "Advanced"}) {
      if (button(28, 106 + 61 * i, 215, 52, title,
                 page == i ? IM_COL32(47, 45, 47, 255) : 0,
                 page == i ? white : muted)) {
        page = i;
        message.clear();
        if ((i == 1 || i == 2 || i == 4) && settingsPath(edit) != shared)
          loadShared();
      }
      i++;
    }
    auto *draw = GetWindowDrawList();
    draw->AddLine(xy(x + 30, y + 548), xy(x + 1130, y + 548),
                  IM_COL32(72, 70, 71, 255));
    if (page == 0) {
      field(1, 96, "Game folder", "Folder containing game_scarlett_master.exe");
      field(0, 192, "Launcher files", "Choose a writable folder");
      field(3, 288, "Proton folder", "Automatic download");
      field(4, 384, "Patched RADV manifest",
            "Find or build automatically on RDNA1");
      text(320, 479, 18,
           "Changing the launcher folder selects a separate installation.",
           muted);
    } else if (page == 1) {
      choice(5, 106, "Resolution",
             {{"1920x1080", "1920 × 1080"},
              {"2560x1440", "2560 × 1440"},
              {"3840x2160", "3840 × 2160"},
              {"1280x720", "1280 × 720"},
              {"1280x800", "1280 × 800"},
              {"1664x936", "1664 × 936"},
              {"1680x1050", "1680 × 1050"},
              {"1920x1200", "1920 × 1200"},
              {"2560x1600", "2560 × 1600"},
              {"3440x1440", "3440 × 1440"},
              {"3840x2400", "3840 × 2400"}});
      choice(8, 194, "Window mode",
             {{"default", "Game default"},
              {"borderless", "Borderless"},
              {"windowed", "Windowed"}});
      choice(6, 282, "Frame rate limit",
             {{"default", "Game default"},
              {"20", "20 fps"},
              {"30", "30 fps"},
              {"40", "40 fps"},
              {"60", "60 fps"}});
      choice(9, 370, "V-sync",
             {{"Default", "Game default"}, {"0", "Off"}, {"1", "On"}});
    } else if (page == 2) {
      choice(10, 106, "Console profile",
             {{"series-s", "Xbox Series S"}, {"series-x", "Xbox Series X"}});
      refreshProfile();
      label(320, 193, 22, "Graphics preset", white);
      SetCursorPos(xy(770, 183));
      SetNextItemWidth(378 * k);
      if (BeginCombo("##preset", edit[11].c_str())) {
        for (size_t i = 0; i < profiles.size(); i++)
          if (Selectable(profiles[i].c_str(), edit[11] == profiles[i], 0,
                         xy(0, 42))) {
            applyProfile(draft, i);
            edit[11] = profiles[i];
          }
        EndCombo();
      }
      choice(7, 260, "Upscaler",
             {{"default", "Automatic"},
              {"off", "Game default (TAAU)"},
              {"dlss", "DLSS"},
              {"fsr", "FSR"},
              {"xess", "XeSS"},
              {"dittosr", "DittoSR"}});
      text(320, 344, 20,
           "Graphics settings are shared with F10. Presets leave the upscaler "
           "unchanged.",
           muted);
      text(320, 386, 20,
           edit[11] == "Max quality"
               ? "Max quality can exceed 8 GB of VRAM. Check memory use during "
                 "play."
               : "A preset changes 54 values. Fine-tune them in Advanced.",
           gold);
      if (button(320, 442, 314, 52, "Advanced settings", white, black))
        page = 4;
      text(663, 456, 20, std::to_string(draft.size()) + " custom values", gold);
    } else if (page == 4) {
      advanced();
    } else {
      field(2, 106, "Save data folder", "Use the Proton prefix");
      text(320, 205, 19,
           "Select your data root, the folder containing the title ID.", white);
      text(320, 245, 19,
           "Leave blank to use this installation's default saves. Files are "
           "never moved.",
           muted);
    }
    if (!message.empty())
      text(320, 511, 17, message, gold);
    if (page == 4) {
      if (button(28, 575, 250, 48, "Clear overrides", 0, muted))
        draft.clear();
    } else if (page == 2) {
      if (button(28, 575, 260, 48, "Reset graphics", 0, muted)) {
        edit[10] = "series-s";
        edit[7] = "default";
        draft.clear();
      }
    } else if (button(28, 575, 218, 48, "Reset display", 0, muted)) {
      edit[5] = "1920x1080";
      for (int j = 6; j < 10; j++)
        edit[j] = j == 9 ? "Default" : "default";
    }
    if (button(743, 575, 156, 48, "Discard", 0, white) ||
        IsKeyPressed(ImGuiKey_Escape)) {
      settings = false;
      message.clear();
    }
    if (button(920, 575, 208, 48, "Save changes", white, black))
      save();
    End();
    PopStyleColor();
  }
  void draw(float w, float h) {
    poll();
    auto *d = GetBackgroundDrawList();
    auto a = IM_COL32(216, 25, 215, 255), b = IM_COL32(235, 104, 143, 255);
    d->AddRectFilledMultiColor({0, 0}, xy(w, h * .46f), a, a, b, b);
    d->AddRectFilledMultiColor(xy(0, h * .46f), xy(w, h * .81f), b, b, gold,
                               gold);
    d->AddRectFilled(xy(0, h * .81f), xy(w, h), gold);
    if (settings) {
      options(w, h);
      return;
    }
    SetNextWindowPos({0, 0});
    SetNextWindowSize(xy(w, h));
    Begin("Guffy", nullptr,
          ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoBackground |
              ImGuiWindowFlags_NoMove);
    BeginDisabled(settings || pid);
    label(48, 34, 29, "Güffy");
    if (button(w - 340, 23, 140, 48, "Settings", 0, black))
      open(1);
    if (button(w - 198, 23, 158, 48, "Local saves", 0, black))
      open(3);
    string title = pid      ? (job == "play"    ? "Playing"
                               : job == "setup" ? "Preparing Güffy"
                                                : "Checking files")
                   : failed ? "Needs attention"
                   : ready  ? "Ready to play"
                            : "Let's get set up";
    string caption = message;
    if (pid && job == "setup")
      caption = lastline(log);
    if (caption.empty())
      caption =
          ready ? string("GTA VI    /    Series ") +
                      (cfg[10] == "series-x" ? "X" : "S") + "    /    " + cfg[5]
          : cfg[1].empty()
              ? "Choose your game folder and where to keep launcher files."
          : setupReason == 42 ? "Install or refresh the private RDNA1 driver."
          : setupReason == 43
              ? "Build the updated runtime. Your driver is ready."
              : "Prepare the runtime and Proton prefix.";
    label(44, h - 295, 88, title, black, w - 96);
    label(48, h - 185, 23, caption, black, w - 96);
    d->AddLine(xy(0, h - 145), xy(w, h - 145), black, 2);
    if (button(48, h - 107, 248, 66,
               pid                 ? "Working..."
               : ready             ? "Play"
               : cfg[1].empty()    ? "Get started"
               : setupReason == 42 ? "Patch RADV"
               : setupReason == 43 ? "Update runtime"
                                   : "Set up",
               black, white)) {
      if (cfg[1].empty() || !fs::exists(location))
        open(0);
      else
        run(ready ? "play" : "setup");
    }
    if (button(323, h - 102, 182, 56, "Game files", 0, black))
      open(0);
    EndDisabled();
    if (fs::exists(log) &&
        button(w - 225, h - 102, 178, 56, "View log", 0, black)) {
      auto child = fork();
      if (child == 0) {
        execlp("xdg-open", "xdg-open", log.c_str(), nullptr);
        _exit(1);
      }
    }
    End();
  }
};

static void icon(SDL_Window *win) {
  png_image im{};
  im.version = PNG_IMAGE_VERSION;
  if (!png_image_begin_read_from_file(&im, "launcher/guffy.png"))
    return;
  im.format = PNG_FORMAT_RGBA;
  std::vector<uint8_t> bytes(PNG_IMAGE_SIZE(im));
  if (png_image_finish_read(&im, nullptr, bytes.data(), 0, nullptr)) {
    auto *surface = SDL_CreateRGBSurfaceWithFormatFrom(
        bytes.data(), im.width, im.height, 32, im.width * 4,
        SDL_PIXELFORMAT_RGBA32);
    if (surface) {
      SDL_SetWindowIcon(win, surface);
      SDL_FreeSurface(surface);
    }
  }
  png_image_free(&im);
}

int main(int argc, char **argv) {
  umask(077);
  if (!getenv("HOME"))
    return 1;
  bool smoke = argc == 2 && string(argv[1]) == "--smoke-test";
  const char *desktopId = "io.github._14vrm.Guffy";
  SDL_setenv("SDL_VIDEO_X11_WMCLASS", desktopId, 1);
  SDL_setenv("SDL_VIDEO_WAYLAND_WMCLASS", desktopId, 1);
  SDL_SetHint("SDL_APP_ID", desktopId);
  if (SDL_Init(SDL_INIT_VIDEO | SDL_INIT_TIMER) != 0) {
    std::cerr << SDL_GetError();
    return 1;
  }
  auto *win = SDL_CreateWindow(
      "Güffy", SDL_WINDOWPOS_CENTERED, SDL_WINDOWPOS_CENTERED, 1280, 720,
      SDL_WINDOW_RESIZABLE | (smoke ? SDL_WINDOW_HIDDEN : 0));
  if (!win)
    return 1;
  SDL_SetWindowMinimumSize(win, 800, 480);
  icon(win);
  auto *renderer = SDL_CreateRenderer(win, -1, SDL_RENDERER_PRESENTVSYNC);
  if (!renderer)
    renderer = SDL_CreateRenderer(win, -1, SDL_RENDERER_SOFTWARE);
  if (!renderer)
    return 1;
  CreateContext();
  auto &io = GetIO();
  io.IniFilename = nullptr;
  io.ConfigFlags |= ImGuiConfigFlags_NavEnableKeyboard;
  for (auto font :
       {"launcher/font.ttf", "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"}) {
    if (!fs::exists(font))
      continue;
    normal = io.Fonts->AddFontFromFileTTF(font, 24);
    hero = io.Fonts->AddFontFromFileTTF(font, 88);
    break;
  }
  if (!normal)
    normal = hero = io.Fonts->AddFontDefault();
  ImGui_ImplSDL2_InitForSDLRenderer(win, renderer);
  ImGui_ImplSDLRenderer2_Init(renderer);
  if (smoke) {
    Overrides values;
    for (size_t i = 0; i < profiles.size(); i++) {
      applyProfile(values, i);
      if (!matches(values, i) || values.size() != 54)
        return 3;
    }
  }
  App app;
  if (smoke) {
    for (int i = 0; app.pid && i < 500; i++) {
      app.poll();
      SDL_Delay(10);
    }
    if (app.pid)
      return 4;
  }
  bool quit = false;
  int frame = 0;
  while (!quit) {
    SDL_Event event;
    while (SDL_PollEvent(&event)) {
      ImGui_ImplSDL2_ProcessEvent(&event);
      if (event.type == SDL_QUIT) {
        if (app.pid)
          SDL_MinimizeWindow(win);
        else
          quit = true;
      }
    }
    if (app.pid && app.job == "play" && !smoke) {
      SDL_MinimizeWindow(win);
      while (app.pid) {
        app.poll();
        SDL_Delay(250);
        SDL_PumpEvents();
      }
      SDL_RestoreWindow(win);
    }
    int w, h;
    SDL_GetWindowSize(win, &w, &h);
    k = std::min(w / 1280.f, h / 720.f);
    ImGui_ImplSDLRenderer2_NewFrame();
    ImGui_ImplSDL2_NewFrame();
    ImGuiStyle style;
    style.WindowPadding = {0, 0};
    style.FramePadding = {15, 10};
    style.FrameRounding = 11;
    style.WindowRounding = 19;
    style.WindowBorderSize = 0;
    style.ItemSpacing = {9, 10};
    style.Colors[ImGuiCol_FrameBg] = color(IM_COL32(47, 45, 46, 255));
    style.Colors[ImGuiCol_Button] = color(IM_COL32(57, 53, 55, 255));
    style.Colors[ImGuiCol_Header] = color(IM_COL32(80, 63, 74, 255));
    style.Colors[ImGuiCol_HeaderHovered] = color(IM_COL32(119, 68, 95, 255));
    style.Colors[ImGuiCol_CheckMark] = color(gold);
    style.ScaleAllSizes(k);
    GetStyle() = style;
    io.FontGlobalScale = k;
    NewFrame();
    app.draw(w / k, h / k);
    Render();
    SDL_RenderClear(renderer);
    ImGui_ImplSDLRenderer2_RenderDrawData(GetDrawData(), renderer);
    if (smoke) {
      if (auto dir = getenv("GUFFY_CAPTURE")) {
        auto *surface = SDL_CreateRGBSurfaceWithFormat(
            0, w, h, 32, SDL_PIXELFORMAT_ARGB8888);
        if (SDL_RenderReadPixels(renderer, nullptr, surface->format->format,
                                 surface->pixels, surface->pitch) != 0)
          return 2;
        SDL_SaveBMP(
            surface,
            (string(dir) + "/frame" + std::to_string(frame) + ".bmp").c_str());
        SDL_FreeSurface(surface);
      }
      if (frame == 0)
        app.open(0);
      if (frame == 2)
        app.page = 1;
      if (frame == 4)
        app.page = 2;
      if (frame == 6)
        app.page = 4;
      if (++frame > 8)
        quit = true;
    }
    SDL_RenderPresent(renderer);
    SDL_Delay(app.pid ? 70 : 12);
  }
  ImGui_ImplSDLRenderer2_Shutdown();
  ImGui_ImplSDL2_Shutdown();
  DestroyContext();
  SDL_DestroyRenderer(renderer);
  SDL_DestroyWindow(win);
  SDL_Quit();
}
