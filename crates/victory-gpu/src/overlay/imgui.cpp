// Dear ImGui backend for the cached RGB upload panels. Only our font atlas
// is used. Render under the Rust panel lock, never on a command worker.
#include "imgui.h"
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
struct Label {
  const char *text;
  uint32_t length, color;
  float x, y, size, width;
};
struct Card {
  float x, y, w, h, radius;
  uint32_t color;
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
              dst[k] = std::clamp(
                  dst[k] +
                      (((a.col >> (8 * k)) & 255) * 1.f - dst[k]) * opacity,
                  0.f, 255.f);
          }
      }
    }
}

extern "C" void guffy_panel(unsigned char *rgb, int w, int h,
                            const Label *labels, size_t n, const Card *cards,
                            size_t count) {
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
  unsigned char *alpha;
  int tw, th;
  io.Fonts->GetTexDataAsAlpha8(&alpha, &tw, &th);
  io.DisplaySize = ImVec2(float(w), float(h));
  ImGui::NewFrame();
  auto *draw = ImGui::GetBackgroundDrawList();
  for (size_t i = 0; i < count; i++) {
    auto &c = cards[i];
    draw->AddRectFilled({c.x, c.y}, {c.x + c.w, c.y + c.h}, c.color, c.radius);
  }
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
  ImGui::Render();
  render(rgb, w, h, alpha, tw, th);
}
