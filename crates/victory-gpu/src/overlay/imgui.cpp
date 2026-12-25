// Dear ImGui backend for the cached RGB upload panels. Only our font atlas
// is used. Render under the Rust panel lock, never on a command worker.
#include "../../../../launcher/theme.h"
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
struct Label {
  const char *text;
  uint32_t length, color;
  float x, y, size, width;
};
struct Cell {
  const char *text;
  uint32_t length, row, column, selected;
  float slider;
};

static void render(unsigned char *rgb, int w, int h, unsigned char *alpha,
                   int tw, int th) {
  auto *data = ImGui::GetDrawData();
  for (auto *list : data->CmdLists)
    for (auto &cmd : list->CmdBuffer) {
      const auto *idx = list->IdxBuffer.Data + cmd.IdxOffset;
      const auto *v = list->VtxBuffer.Data + cmd.VtxOffset;
      for (unsigned i = 0; i < cmd.ElemCount; i += 3) {
        const auto &a = v[idx[i]], &b = v[idx[i + 1]], &c = v[idx[i + 2]];
        auto p = a.pos, q = b.pos, r = c.pos;
        const float det = (q.x - p.x) * (r.y - p.y) - (r.x - p.x) * (q.y - p.y);
        if (std::abs(det) < 0.00001f)
          continue;
        int x0 = std::max(0, int(std::min({p.x, q.x, r.x}))),
            x1 = std::min(w, int(std::ceil(std::max({p.x, q.x, r.x}))));
        int y0 = std::max(0, int(std::min({p.y, q.y, r.y}))),
            y1 = std::min(h, int(std::ceil(std::max({p.y, q.y, r.y}))));
        x0 = std::max(x0, int(cmd.ClipRect.x));
        x1 = std::min(x1, int(cmd.ClipRect.z));
        y0 = std::max(y0, int(cmd.ClipRect.y));
        y1 = std::min(y1, int(cmd.ClipRect.w));
        for (int y = y0; y < y1; y++)
          for (int x = x0; x < x1; x++) {
            auto dx = x + .5f - p.x, dy = y + .5f - p.y;
            float u = (dx * (r.y - p.y) - dy * (r.x - p.x)) / det;
            float t = (dy * (q.x - p.x) - dx * (q.y - p.y)) / det;
            if (u < 0 || t < 0 || u + t > 1)
              continue;
            auto sample = [&](float a, float b, float c) {
              return a + (b - a) * u + (c - a) * t;
            };
            int sx =
                std::clamp(int(sample(a.uv.x, b.uv.x, c.uv.x) * tw), 0, tw - 1);
            int sy =
                std::clamp(int(sample(a.uv.y, b.uv.y, c.uv.y) * th), 0, th - 1);
            float opacity = alpha[sy * tw + sx] *
                            sample(a.col >> 24, b.col >> 24, c.col >> 24) /
                            65025.f;
            auto *dst = rgb + 3 * (y * w + x);
            for (int k = 0; k < 3; k++)
              dst[k] = std::clamp(dst[k] + (sample((a.col >> (8 * k)) & 255,
                                                   (b.col >> (8 * k)) & 255,
                                                   (c.col >> (8 * k)) & 255) -
                                            dst[k]) *
                                               opacity,
                                  0.f, 255.f);
          }
      }
    }
}

static ImGuiIO &context(int w, int h) {
  static auto *ctx = ImGui::CreateContext();
  ImGui::SetCurrentContext(ctx);
  auto &io = ImGui::GetIO();
  io.IniFilename = nullptr;
  io.LogFilename = nullptr;
  if (io.Fonts->Fonts.empty()) {
#ifdef _WIN32
    const char *path = std::getenv("GUFFY_OVERLAY_FONT");
    if (!path)
      path = "C:/windows/Fonts/arial.ttf";
#else
    const char *path = "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf";
#endif
    if (auto f = fopen(path, "rb")) {
      fclose(f);
      io.Fonts->AddFontFromFileTTF(path, 24);
    }
    if (io.Fonts->Fonts.empty())
      io.Fonts->AddFontDefault();
  }
  io.DisplaySize = ImVec2(float(w), float(h));
  io.ConfigInputTrickleEventQueue = false;
  return io;
}
static void paint(unsigned char *rgb, int w, int h) {
  ImGui::Render();
  unsigned char *alpha;
  int tw, th;
  ImGui::GetIO().Fonts->GetTexDataAsAlpha8(&alpha, &tw, &th);
  render(rgb, w, h, alpha, tw, th);
}
extern "C" void guffy_hud(unsigned char *rgb, int w, int h, const Label *labels,
                          size_t n) {
  auto &io = context(w, h);
  unsigned char *alpha;
  int tw, th;
  io.Fonts->GetTexDataAsAlpha8(&alpha, &tw, &th);
  ImGui::NewFrame();
  auto *draw = ImGui::GetBackgroundDrawList();
  for (size_t i = 0; i < n; i++) {
    auto &l = labels[i];
    if (!l.length)
      continue;
    auto end = l.text + l.length;
    auto font = ImGui::GetFont();
    auto measured = font->CalcTextSizeA(l.size, 1e6f, 0, l.text, end).x;
    auto size = l.size * std::min(1.f, l.width / std::max(measured, 1.f));
    draw->AddText(font, size, {l.x, l.y + (l.size - size) / 2}, l.color, l.text,
                  end);
  }
  paint(rgb, w, h);
}

// Cache the actual ImGui selectable bounds. Pointer motion does not need
// to rerasterize the menu until the highlighted row changes.
struct Bounds {
  ImVec2 lo, hi;
};
static Bounds items[14];
extern "C" int guffy_hover(float x, float y) {
  for (int i = 0; i < 14; i++) {
    const auto &b = items[i];
    if (x >= b.lo.x && x < b.hi.x && y >= b.lo.y && y < b.hi.y)
      return i;
  }
  return -1;
}

// One widget tree for both cached rendering and input. A tap runs the same
// layout without uploading pixels. Only the HLE settings owner commits edits.
static int settings(const Cell *cells, size_t n, float k, int rows) {
  using namespace ImGui;
  using namespace guffy;
  auto pos = [k](float x, float y) { return ImVec2(x * k, y * k); };
  auto at = [&](float x, float y) { SetCursorPos(pos(x, y)); };
  auto style = [](ImGuiCol token, ImU32 value) {
    PushStyleColor(token, value);
  };
  int action = -1;
  auto hit = [&](int code) {
    if (IsItemClicked())
      action = code;
  };
  auto &io = GetIO();
  auto *bg = GetBackgroundDrawList();
  const auto sz = io.DisplaySize;
  bg->AddRectFilledMultiColor({0, 0}, pos(1440, 550), pink, pink, coral, coral);
  bg->AddRectFilledMultiColor(pos(0, 550), sz, coral, coral, gold, gold);
  SetNextWindowPos(pos(16, 16));
  SetNextWindowSize(pos(1408, 992));
  PushStyleVar(ImGuiStyleVar_WindowPadding, {0, 0});
  PushStyleVar(ImGuiStyleVar_WindowRounding, 20 * k);
  PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0);
  PushStyleVar(ImGuiStyleVar_FrameRounding, 11 * k);
  PushStyleVar(ImGuiStyleVar_ItemSpacing, {0, 0});
  style(ImGuiCol_WindowBg, panel);
  style(ImGuiCol_Header, IM_COL32(57, 48, 45, 255));
  style(ImGuiCol_FrameBg, field);
  style(ImGuiCol_SliderGrab, white);
  style(ImGuiCol_SliderGrabActive, gold);
  Begin("GuffySettings", nullptr,
        ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove |
            ImGuiWindowFlags_NoSavedSettings);
  auto *dl = GetWindowDrawList();
  auto text = [&](float x, float y, float size, float width, ImU32 color,
                  const char *s, const char *end = nullptr) {
    if (!end)
      end = s + strlen(s);
    if (s == end)
      return;
    const float len = GetFont()->CalcTextSizeA(size, 1e6f, 0, s, end).x;
    const float fitted = size * std::min(1.f, width / std::max(len, 1.f));
    at(x, y + (size - fitted) * 0.5f);
    SetWindowFontScale(fitted * k / GetFont()->FontSize);
    style(ImGuiCol_Text, color);
    TextUnformatted(s, end);
    PopStyleColor();
  };
  auto button = [&](float x, float y, float w, float h, const char *label,
                    ImU32 fill, ImU32 fg, int code) {
    at(x, y);
    SetWindowFontScale(24 * k / GetFont()->FontSize);
    style(ImGuiCol_Button, fill);
    style(ImGuiCol_Text, fg);
    PushID(code);
    Button(label, pos(w, h));
    hit(code);
    PopID();
    PopStyleColor(2);
  };
  auto line = [&](float x, float y, float width) {
    dl->AddLine(pos(16 + x, 16 + y), pos(16 + x + width, 16 + y),
                IM_COL32(62, 59, 61, 255), std::max(1.f, k));
  };
  text(32, 28, 40, 246, white, "Settings");
  text(32, 79, 19, 223, gold, "Güffy   /   F10");
  line(30, 911, 1348);
  for (auto &item : items)
    item = {};
  bool seen[14] = {};
  for (size_t i = 0; i < n; i++) {
    const auto &v = cells[i];
    const auto *s = v.text, *end = s + v.length;
    if (!v.length)
      continue;
    if (v.row == 0) {
      if (v.column < 4) {
        std::string name(s, end);
        button(26, 139 + v.column * 69, 234, 58, name.c_str(),
               v.selected ? field : 0, v.selected ? white : muted, v.column);
        if (v.selected)
          dl->AddRectFilled(pos(42, 167 + v.column * 69),
                            pos(47, 201 + v.column * 69), gold, 2 * k);
      }
    } else if (v.row == 1) {
      text(v.column == 1 ? 300 : 427, 74, 20, v.column == 1 ? 118 : 937, muted,
           s, end);
    } else if (v.row == 2) {
      text(v.column < 60 ? 300 : 1250, 28, 26, v.column < 60 ? 925 : 127,
           v.column < 60 ? white : gold, s, end);
    } else if (v.row >= 4 && v.row < 4u + rows) {
      const int j = v.row - 4;
      float y = 121 + 46 * j;
      if (!seen[j]) {
        seen[j] = true;
        at(285, y);
        PushID(j);
        Selectable("##option", v.selected, 0, pos(1095, 46));
        hit(10 + j);
        auto normalize = [k](ImVec2 v) { return ImVec2(v.x / k, v.y / k); };
        items[j] = {normalize(GetItemRectMin()), normalize(GetItemRectMax())};
        PopID();
        line(300, y + 45, 1065);
        if (v.selected)
          dl->AddRectFilled(pos(301, y + 22), pos(305, y + 55), gold, 2 * k);
        if (v.slider >= 0) {
          float mark = v.slider;
          at(825, y + 6);
          PushStyleVar(ImGuiStyleVar_FramePadding, pos(0, 6));
          PushStyleVar(ImGuiStyleVar_GrabMinSize, 20 * k);
          SetWindowFontScale(22 * k / GetFont()->FontSize);
          SetNextItemWidth(278 * k);
          PushID(j);
          SliderFloat("##fov", &mark, 0, 1, "", ImGuiSliderFlags_NoInput);
          PopID();
          PopStyleVar(2);
        } else {
          dl->AddRectFilled(pos(746, y + 21), pos(1124, y + 56), field, 8 * k);
        }
      }
      if (v.column < 21)
        text(307, y + 11, 23, 402, white, s, end);
      else if (v.column < 60)
        text(745, y + 11, 23, v.slider >= 0 ? 74 : 346,
             v.selected ? gold : white, s, end);
      else if (v.column < 70)
        text(1130, y + 12, 20, v.slider >= 0 ? 114 : 228, muted, s, end);
      else
        text(1260, y + 12, 20, 103, muted, s, end);
    } else if (v.row >= 5u + rows && v.row < 10u + rows) {
      auto j = v.row - 5 - rows;
      text(300, 776 + 25 * j, 21, 1066,
           j < 2    ? white
           : j == 4 ? gold
                    : muted,
           s, end);
    }
  }
  text(34, 787, 19, 211, muted, "Changes save on");
  text(34, 813, 19, 211, white, "confirmation");
  const char *keys[] = {"Up", "Down", "Previous", "Next", "Back", "Confirm"};
  for (int i = 0; i < 6; i++)
    button(30 + 226 * i, 928, 214, 50, keys[i],
           i == 5   ? white
           : i == 4 ? 0
                    : field,
           i == 5 ? black : white, 30 + i);
  End();
  PopStyleColor(5);
  PopStyleVar(5);
  return action;
}

extern "C" int guffy_menu(unsigned char *rgb, int w, int h, const Cell *cells,
                          size_t n, float k, int rows, float x, float y) {
  if (rows != 14 || w < 1 || h < 1)
    return -1;
  auto &io = context(w, h);
  unsigned char *alpha;
  int tw, th;
  io.Fonts->GetTexDataAsAlpha8(&alpha, &tw, &th);
  if (!rgb) {
    // Prime ImGui's hovered window even when a HUD update was the last frame.
    ImGui::NewFrame();
    settings(cells, n, k, rows);
    ImGui::EndFrame();
    io.AddMousePosEvent(x * k, y * k);
    io.AddMouseButtonEvent(0, true);
  }
  ImGui::NewFrame();
  int action = settings(cells, n, k, rows);
  if (rgb)
    paint(rgb, w, h);
  else {
    ImGui::EndFrame();
    io.AddMouseButtonEvent(0, false);
    io.AddMousePosEvent(-FLT_MAX, -FLT_MAX);
    ImGui::NewFrame();
    ImGui::EndFrame();
  }
  return action;
}
