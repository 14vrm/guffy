#define RS "RootConstants(num32BitConstants=40, b0), DescriptorTable(SRV(t0, flags=DESCRIPTORS_VOLATILE)), DescriptorTable(UAV(u0)), UAV(u1), UAV(u2)"
#define CX 64
#define CY 36
#define CELLS (CX * CY)
#define PX 160
#define PY 90
cbuffer Set : register(b0) {
    float level; float constant; float strength; float radius;
    float near; float tan_y; uint width; uint height;
    float follow; float most; float air; float once;
    uint chroma_scrub;
    float least;
    uint hybrid;
    uint frame_lo;
    uint frame_hi; uint camera_valid; float camera_near; float camera_tan;
    float4 camera_right; float4 camera_up; float4 camera_forward; float4 camera_at;
    float camera_far; float camera_aspect; uint no_ray; uint time_ms;
};
Texture2D<float> depth : register(t0);
// Cells: the light they send out (then, at CELLS, the slow mean), from
// CELLS + 1 on where they are, from SHARES on the share of the title's own
// light at each of the 25 places of a cell the keep reads (x; y: written).
#define SHARES (2 * CELLS + 1)
RWStructuredBuffer<float4> cells : register(u1);
// Three a point: red, green and blue, each a mean and a direction.
RWStructuredBuffer<float4> points : register(u2);
#define POINTS_READY (PX * PY * 3)
#define HX 320
#define HY 180
#define TX 80
#define TY 45
#define SNAP_META (SHARES + 25 * CELLS)
#define HIST_META (SNAP_META + 6)
#define SNAP_DEPTH (HIST_META + 6)
#define HIST_DEPTH (SNAP_DEPTH + HX * HY)
#define TRACE (HIST_DEPTH + HX * HY)
#define MEAN_META (TRACE + TX * TY)
#define CLUSTERS (CELLS / 4)
#define CLUSTER_POS (MEAN_META + 4)
#define CLUSTER_LIGHT (CLUSTER_POS + CLUSTERS)

uint2 ready_grid() {
    float2 g = points[POINTS_READY].yz;
    if (all(g == float2(TX, TY))) return uint2(TX, TY);
    if (all(g == float2(64, 36))) return uint2(64, 36);
    if (all(g == float2(48, 27))) return uint2(48, 27);
    return uint2(PX, PY);
}

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);
// `VICTORY_AMBIENT_HOLD` (#305): the slow mean's share of a point's light (0:
// the old 0.2), and the mean falls four times slower than it rises, so a lamp
// leaving the view no longer darkens the room at once.
#ifndef HOLD
#define HOLD 0.0
#endif
static const float MEAN_SHARE = HOLD > 0.0 ? HOLD : 0.2;

bool finite1(float v) { return (asuint(v) & 0x7f800000u) != 0x7f800000u; }
bool finite3(float3 v) { return all((asuint(v) & 0x7f800000u) != 0x7f800000u); }
bool finite4(float4 v) { return all((asuint(v) & 0x7f800000u) != 0x7f800000u); }

float3 local_probe(float2 uv, float3 fallback) {
    fallback = finite3(fallback) ? max(fallback, 0.0) : 0.0;
    if (!(points[POINTS_READY].x > 0.0)) return fallback;
    uint2 grid = ready_grid();
    uint2 q = min(uint2(saturate(uv) * float2(grid)), grid - 1);
    uint i = (q.y * grid.x + q.x) * 3;
    float3 probe = float3(points[i].w, points[i + 1].w, points[i + 2].w);
    return finite3(probe) ? max(probe, 0.0) : fallback;
}

float3 cap_luma(float3 value, float ceiling) {
    if (!finite3(value)) return 0.0;
    value = max(value, 0.0);
    float has = dot(value, LUMA);
    return has > max(ceiling, 0.0) ? value * (max(ceiling, 0.0) / has) : value;
}

float3 limit_probe_light(float3 was, float3 found, float ceiling, uint no_ray) {
    was = finite3(was) ? max(was, 0.0) : 0.0;
    if (no_ray != 0) {
        return min(was, max(found, 0.0) * min(ceiling, 1.5));
    }
    float top = max(dot(found, LUMA) * ceiling, 1e-6);
    return was * min(1.0, top / max(dot(was, LUMA), 1e-6));
}

float3 mix_specular(float3 found, float3 sky, float share) {
    found = finite3(found) ? max(found, 0.0) : 0.0;
    sky = finite3(sky) ? max(sky, 0.0) : 0.0;
    sky = min(cap_luma(sky, dot(found, LUMA)), found);
    return lerp(found, sky, saturate(share));
}

// The point seen at a texel, in metres from the eye (x right, y up, z away).
float3 seen(int2 p, float2 size) {
    float d = depth.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0));
    if (!finite1(d) || d < 0.0 || d > 1.0) d = 0.0;
    float z = min(near / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * tan_y * size.x / size.y * z, -ndc.y * tan_y * z, z);
}


float camera_z(float d, float n, float f) {
    return min(n * f / max(n + saturate(d) * (f - n), 1e-6), 1000.0);
}

float3 camera_seen(int2 p) {
    float2 size = float2(width, height);
    p = clamp(p, int2(0, 0), int2(size) - 1);
    float d = depth.Load(int3(p, 0));
    if (!finite1(d) || d < 0.0 || d > 1.0) return float3(0.0, 0.0, 1000.0);
    float z = camera_z(d, camera_near, camera_far);
    float2 uv = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(uv.x * camera_tan * camera_aspect * z, -uv.y * camera_tan * z, z);
}

bool history_valid() {
    float4 h = cells[HIST_META];
    uint old_lo = asuint(h.x), old_hi = asuint(h.y);
    bool adjacent = old_lo == 0xffffffffu ? frame_lo == 0 && frame_hi == old_hi + 1
                                        : frame_lo == old_lo + 1 && frame_hi == old_hi;
    float4 projection = cells[HIST_META + 1];
    return camera_valid != 0 && h.z == 1.0 && adjacent &&
        abs(projection.z - camera_aspect) < 0.02 * camera_aspect &&
        abs(projection.x - camera_tan) < 0.2 * camera_tan &&
        dot(cells[HIST_META + 4].xyz, camera_forward.xyz) > 0.5 &&
        length(cells[HIST_META + 5].xyz - camera_at.xyz) < 15.0;
}

uint2 probe_grid() {
    if (hybrid != 0) return uint2(TX, TY);
#ifdef PERF_PROBES
    if (no_ray != 0) return uint2(PERF_PROBES, PERF_PROBES * 9 / 16);
#endif
    return no_ray != 0 ? uint2(TX, TY) : uint2(PX, PY);
}

float3 stable_miss(float4 room, float4 recent, float share) {
    if (room.a <= 0.0 || recent.a <= 0.0 || !finite3(room.rgb) || !finite3(recent.rgb))
        return 0.0;
    float luma = min(dot(max(room.rgb, 0.0), LUMA), dot(max(recent.rgb, 0.0), LUMA));
    return max(luma, 0.0) * max(share, 0.0);
}

float turn_hold(float previous, float before, float recent, float seconds, float alignment, float moved, bool continuous) {
#ifndef TURN_HOLD
    return 0.0;
#else
    if (!continuous || !finite1(previous) || !finite1(before) || !finite1(recent) ||
        !finite1(seconds) || !finite1(alignment) || !finite1(moved) ||
        moved > 1.25 || alignment < 0.5 || seconds > 0.5) return 0.0;
    float held = max(previous - max(seconds, 0.0) * 0.025, 0.0);
    if (alignment < 0.99995 && recent < before) held = max(held, 0.25 * (before - recent));
    return min(held, 0.04);
#endif
}

float visible_turn_hold() {
    if (camera_valid == 0 || no_ray == 0) return 0.0;
    float4 meta = cells[MEAN_META];
    uint lo = asuint(meta.x), hi = asuint(meta.y);
    bool same = frame_lo == lo && frame_hi == hi;
    bool adjacent = lo == 0xffffffffu ? frame_lo == 0 && frame_hi == hi + 1
                                      : frame_lo == lo + 1 && frame_hi == hi;
    float4 previous = cells[MEAN_META + 3];
    float seconds = float(time_ms - asuint(meta.w)) * 0.001;
    return turn_hold(previous.w, 0.0, 0.0, seconds,
        dot(previous.xyz, camera_forward.xyz), length(cells[MEAN_META + 1].xyz - camera_at.xyz),
        meta.z == 1.0 && (same || adjacent));
}

float3 blend_trace(float3 found, float4 traced, float scale) {
    if (!finite4(traced) || traced.w <= 0.0) return found;
    float confidence = saturate(traced.w);
    float3 contribution = min(max(traced.rgb, 0.0) * scale, max(found, 0.0) * confidence);
    return found * (1.0 - 0.5 * confidence) + 0.5 * contribution;
}

#define PACKED_POS (CLUSTER_LIGHT + CLUSTERS)
#define PACKED_LIGHT (PACKED_POS + CELLS)
#define PACKED_COUNT (PACKED_LIGHT + CELLS)
#define WORLD_RGB_META (PACKED_COUNT + 1)
#define WORLD_POS_META (WORLD_RGB_META + 6)
#define WORLD_RGB (WORLD_POS_META + 6)
#define WORLD_POS (WORLD_RGB + CELLS)
#define WORLD_STATE (WORLD_POS + CELLS)
#define WORLD_ANCHORS (WORLD_STATE + 3)
#define WORLD_RESULT (WORLD_ANCHORS + 8)
#define PROBE_DEPTH (WORLD_RESULT + TX * TY)

float3 to_world(float3 p) {
    return camera_at.xyz + camera_right.xyz*p.x + camera_up.xyz*p.y + camera_forward.xyz*p.z;
}
float3 to_view_vector(float3 p) {
    return float3(dot(p,camera_right.xyz),dot(p,camera_up.xyz),dot(p,camera_forward.xyz));
}
void world_meta(uint idx) {
    cells[idx] = float4(asfloat(frame_lo),asfloat(frame_hi),float(camera_valid),asfloat(time_ms));
    cells[idx+1] = float4(camera_near,camera_tan,camera_aspect,camera_far);
    cells[idx+2] = camera_right;
    cells[idx+3] = camera_up;
    cells[idx+4] = camera_forward;
    cells[idx+5] = camera_at;
}
bool frame_matches(uint idx) {
    float4 v=cells[idx];
    float4 pr=cells[idx+1];
    return camera_valid!=0 && v.z==1 && asuint(v.x)==frame_lo && asuint(v.y)==frame_hi &&
        abs(pr.x-camera_near)<max(1e-5,.001*camera_near) && abs(pr.y-camera_tan)<.005*camera_tan &&
        abs(pr.z-camera_aspect)<.005*camera_aspect && abs(pr.w-camera_far)<.005*camera_far && dot(cells[idx+2].xyz,camera_right.xyz)>.9999 &&
        dot(cells[idx+3].xyz,camera_up.xyz)>.9999 && dot(cells[idx+4].xyz,camera_forward.xyz)>.9999 &&
        length(cells[idx+5].xyz-camera_at.xyz)<.05;
}
float world_edge(float3 p) {
    float3 v=to_view_vector(p-camera_at.xyz);
    if (v.z<=0.01) return 4.0;
    return max(abs(v.x)/(v.z*camera_tan*camera_aspect),abs(v.y)/(v.z*camera_tan));
}
bool world_continuous() {
    float4 v=cells[WORLD_STATE];
    uint lo=asuint(v.x),hi=asuint(v.y);
    bool same=lo==frame_lo && hi==frame_hi;
    bool next=lo==0xffffffffu ? frame_lo==0 && frame_hi==hi+1 : frame_lo==lo+1 && frame_hi==hi;
    return camera_valid!=0 && no_ray!=0 && v.z==1 && (same||next) &&
        time_ms-asuint(v.w)<=500 && length(cells[WORLD_STATE+1].xyz-camera_at.xyz)<2.0 &&
        dot(cells[WORLD_STATE+2].xyz,camera_forward.xyz)>.5;
}
float world_score(float4 pos,float3 rgb) {
    if(pos.w!=1 || !finite3(pos.xyz) || !finite3(rgb)) return 0.0;
    float peak=max(rgb.r,max(rgb.g,rgb.b)), low=min(rgb.r,min(rgb.g,rgb.b));
    return peak>.15 && low<peak*.45 && dot(rgb,LUMA)>.022 ? min(peak-low,4.0) : 0.0;
}
#ifdef WORLD_UPDATE
groupshared float score[64];
groupshared uint picked[64];
[RootSignature(RS)]
[numthreads(64,1,1)]
void world_update(uint tid:SV_GroupIndex) {
    bool match = no_ray!=0 && frame_matches(WORLD_RGB_META) && frame_matches(WORLD_POS_META);
    uint sector=tid/16, lane=tid%16;
    uint best=0;
    float val=0;
    if(match) {
        for(uint j=lane;j<576;j+=16) {
            uint idx=(sector/2*18+j/32)*CX+sector%2*32+j%32;
            float s=world_score(cells[WORLD_POS+idx],cells[WORLD_RGB+idx].rgb);
            if(s>val) {val=s;best=idx;}
        }
    }
    score[tid]=val;picked[tid]=best;
    GroupMemoryBarrierWithGroupSync();
    [unroll]
    for(uint stride=8;stride>0;stride/=2) {
        if(lane<stride && score[tid+stride]>score[tid]) {
            score[tid]=score[tid+stride];picked[tid]=picked[tid+stride];
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if(tid!=0)return;
    bool continuous=world_continuous();
    bool same=asuint(cells[WORLD_STATE].x)==frame_lo && asuint(cells[WORLD_STATE].y)==frame_hi;
    bool already=continuous && same && cells[WORLD_STATE+1].w>0;
    [unroll]
    for(uint a=0;a<4;a++) {
        uint slot=WORLD_ANCHORS+2*a;
        float4 pos=cells[slot], rgb=cells[slot+1];
        if(!continuous || time_ms-asuint(pos.w)>2200 || (match && !already && rgb.w>0 && world_edge(pos.xyz)<.95))
            cells[slot+1]=0;
    }
    if(match && !already) {
        [unroll]
        for(uint q=0;q<4;q++) {
            if(score[q*16]<=0)continue;
            uint idx=picked[q*16];
            float3 pos=cells[WORLD_POS+idx].xyz;
            float3 rgb=cells[WORLD_RGB+idx].rgb;
            uint chosen=4,empty=4;
            [unroll]
            for(uint a=0;a<4;a++) {
                uint slot=WORLD_ANCHORS+2*a;
                if(cells[slot+1].w<=0)empty=a;
                else if(length(cells[slot].xyz-pos)<.75)chosen=a;
            }
            if(chosen==4)chosen=empty;
            if(chosen==4)continue;
            uint slot=WORLD_ANCHORS+2*chosen;
            cells[slot]=float4(pos,asfloat(time_ms));
            cells[slot+1]=float4(min(rgb,3.0),1.0);
        }
    }
    cells[WORLD_STATE]=float4(asfloat(frame_lo),asfloat(frame_hi),float(camera_valid!=0 && no_ray!=0),asfloat(time_ms));
    cells[WORLD_STATE+1]=float4(camera_at.xyz,match||already?1:0);
    cells[WORLD_STATE+2]=camera_forward;
}
#endif
#ifdef WORLD_REFLECT
[RootSignature(RS)]
[numthreads(8,8,1)]
void world_reflect(uint3 at:SV_DispatchThreadID) {
    if(at.x>=TX || at.y>=TY)return;
    uint idx=WORLD_RESULT+at.y*TX+at.x;
    cells[idx]=0;
    if(!world_continuous())return;
    int2 p=int2((float2(at.xy)+.5)*float2(width,height)/float2(TX,TY));
    float3 c=camera_seen(p);
    if(c.z<.15||c.z>60)return;
    float3 l=camera_seen(p+int2(-1,0)),r=camera_seen(p+int2(1,0));
    float3 u=camera_seen(p+int2(0,-1)),d=camera_seen(p+int2(0,1));
    float3 dx=abs(l.z-c.z)<abs(r.z-c.z)?c-l:r-c;
    float3 dy=abs(u.z-c.z)<abs(d.z-c.z)?c-u:d-c;
    if(max(abs(dx.z),abs(dy.z))>max(.04,.04*c.z))return;
    float3 n=cross(dy,dx);
    if(!finite3(n)||dot(n,n)<1e-16)return;
    n=normalize(n);
    float3 pos=to_world(c), ray=reflect(normalize(c),n);
    float3 result=0;
    [unroll]
    for(uint a=0;a<4;a++) {
        float4 proxy=cells[WORLD_ANCHORS+2*a], rgb=cells[WORLD_ANCHORS+2*a+1];
        float age=float(time_ms-asuint(proxy.w))*.001;
        if(rgb.w<=0 || age>2.2)continue;
        float3 delta=to_view_vector(proxy.xyz-pos);
        float dist=dot(delta,delta);
        if(dist<.04||dist>900)continue;
        float alignment=saturate(dot(delta*rsqrt(dist),ray));
        float off=smoothstep(.92,1.12,world_edge(proxy.xyz));
        float fade=1.0-smoothstep(1.3,2.2,age);
        float strength=pow(alignment,64.0)*off*fade*.22;
        result=max(result,min(rgb.rgb*strength,0.60));
    }
    cells[idx]=float4(cap_luma(result,.18),c.z);
}
#endif

#ifdef SNAPSHOT
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void snapshot(uint3 id : SV_DispatchThreadID) {
    if (id.x >= HX || id.y >= HY) return;
    if (id.x == 0 && id.y == 0) {
        cells[SNAP_META] = float4(asfloat(frame_lo), asfloat(frame_hi), float(camera_valid), camera_near);
        cells[SNAP_META + 1] = float4(camera_tan, camera_far, camera_aspect, 0);
        cells[SNAP_META + 2] = camera_right;
        cells[SNAP_META + 3] = camera_up;
        cells[SNAP_META + 4] = camera_forward;
        cells[SNAP_META + 5] = camera_at;
    }
    if (camera_valid == 0) return;
    int2 p = int2((float2(id.xy) + 0.5) / float2(HX, HY) * float2(width, height));
    float z = camera_seen(p).z;
    cells[SNAP_DEPTH + id.y * HX + id.x] = float4(z, 0, 0, 0);
}
#endif

#ifdef LINK_HISTORY
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void link_history(uint3 id : SV_DispatchThreadID) {
    if (id.x >= HX || id.y >= HY) return;
    float4 saved = cells[SNAP_META];
    float4 proj = cells[SNAP_META + 1];
    bool valid = camera_valid != 0 && saved.z == 1.0 &&
        asuint(saved.x) == frame_lo && asuint(saved.y) == frame_hi &&
        abs(saved.w - camera_near) < 1e-4 &&
        all(abs(proj.xyz - float3(camera_tan, camera_far, camera_aspect)) < 1e-3) &&
        all(abs(cells[SNAP_META + 2].xyz - camera_right.xyz) < 1e-4) &&
        all(abs(cells[SNAP_META + 3].xyz - camera_up.xyz) < 1e-4) &&
        all(abs(cells[SNAP_META + 4].xyz - camera_forward.xyz) < 1e-4) &&
        all(abs(cells[SNAP_META + 5].xyz - camera_at.xyz) < 1e-3);
    if (id.x == 0 && id.y == 0) {
        cells[HIST_META] = float4(saved.xy, valid ? 1.0 : 0.0, saved.w);
        for (uint i = 1; i < 6; ++i) cells[HIST_META + i] = cells[SNAP_META + i];
    }
    if (valid) cells[HIST_DEPTH + id.y * HX + id.x] = cells[SNAP_DEPTH + id.y * HX + id.x];
}
#endif

#ifdef TRACE_DIFFUSE
float3 camera_normal(int2 p, float3 c) {
    float3 l = camera_seen(p + int2(-1, 0));
    float3 r = camera_seen(p + int2(1, 0));
    float3 u = camera_seen(p + int2(0, -1));
    float3 d = camera_seen(p + int2(0, 1));
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    return dot(n, c) > 0.0 ? -n : n;
}

float4 trace_hit(float3 origin, float3 ray, float first,
                 float3 old_right, float3 old_up, float3 old_forward, float3 old_at,
                 float2 old_projection) {
    float prev_gap = -1e4;
    float t = first;
    [loop]
    for (uint k = 0; k < 20; ++k) {
        float3 q = origin + ray * t;
        if (q.z <= 0.01 || t >= 20.0) break;
        float2 uv = float2(q.x / (q.z * camera_tan * camera_aspect),
                          -q.y / (q.z * camera_tan)) * 0.5 + 0.5;
        if (any(uv < 0.0) || any(uv >= 1.0)) break;
        int2 texel = min(int2(uv * float2(width, height)), int2(width, height) - 1);
        float3 surface = camera_seen(texel);
        float gap = q.z - surface.z;
        float bias = 0.025 + 0.008 * q.z;
        float thickness = 0.10 + 0.025 * q.z;
        if (k > 0 && surface.z < 400.0 && prev_gap < -bias && gap >= -bias && gap < thickness) {
            float3 world = camera_at.xyz + surface.x * camera_right.xyz +
                           surface.y * camera_up.xyz + surface.z * camera_forward.xyz - old_at;
            float3 old = float3(dot(world, old_right), dot(world, old_up), dot(world, old_forward));
            if (old.z <= 0.01 || !finite3(old)) return 0;
            float2 old_uv = float2(old.x / (old.z * old_projection.x * old_projection.y),
                                  -old.y / (old.z * old_projection.x)) * 0.5 + 0.5;
            if (any(old_uv < 0.0) || any(old_uv >= 1.0)) return 0;
            uint2 old_texel = min(uint2(old_uv * float2(HX, HY)), uint2(HX-1, HY-1));
            float old_z = cells[HIST_DEPTH + old_texel.y * HX + old_texel.x].x;
            if (!finite1(old_z) || old_z <= 0 || old_z >= 1000 ||
                abs(old_z - old.z) >= 0.05 + 0.035 * old.z) return 0;
            uint2 cell = min(uint2(old_uv * float2(CX, CY)), uint2(CX-1, CY-1));
            float3 rgb = cells[cell.y * CX + cell.x].rgb;
            if (!finite3(rgb)) return 0;
            return float4(max(rgb, 0.0), 1.0);
        }
        if (gap > thickness) break;
        prev_gap = gap;
        t *= 1.35;
    }
    return 0;
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void trace_diffuse(uint3 id : SV_DispatchThreadID) {
    if (id.x >= TX || id.y >= TY) return;
    uint at = TRACE + id.y * TX + id.x;
    if (!history_valid() || cells[CELLS].a == 0.0) {
        cells[at] = 0;
        return;
    }
    int2 p = int2((float2(id.xy) + 0.5) / float2(TX, TY) * float2(width, height));
    float3 c = camera_seen(p);
    if (c.z >= 400.0 || !finite3(c)) {
        cells[at] = 0;
        return;
    }
    float3 n = camera_normal(p, c);
    if (!finite3(n)) {
        cells[at] = 0;
        return;
    }
    float3 axis = abs(n.y) > 0.9 ? float3(1, 0, 0) : float3(0, 1, 0);
    float3 tangent = normalize(cross(axis, n));
    float3 bitangent = cross(n, tangent);
    float3 origin = c + n * max(0.025, 0.006 * c.z);
    float3 old_right = cells[HIST_META + 2].xyz;
    float3 old_up = cells[HIST_META + 3].xyz;
    float3 old_forward = cells[HIST_META + 4].xyz;
    float3 old_at = cells[HIST_META + 5].xyz;
    float2 old_projection = cells[HIST_META + 1].xz;
    float4 sum = 0;
    [loop]
    for (uint i = 0; i < 24; ++i) {
        float rr = (float(i) + 0.5) / 24.0;
        float si, co;
        sincos(float(i) * 2.399963, si, co);
        float3 ray = sqrt(rr) * (co * tangent + si * bitangent) + sqrt(1.0 - rr) * n;
        sum += trace_hit(origin, ray, max(0.05, 0.015 * c.z),
                         old_right, old_up, old_forward, old_at, old_projection);
    }
    cells[at] = sum / 24.0;
}
#endif

#ifdef KEEP
RWTexture2D<float3> radiance : register(u0);
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void keep(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    radiance.GetDimensions(w, h);
#ifdef STABLE_AMBIENT
    float peak = 0.0;
    float3 brightest = 0.0;
#endif
    float3 sum = 0;
    for (uint y = 0; y < 5; y++) for (uint x = 0; x < 5; x++) {
        uint2 p = uint2((float2(at.xy) + (float2(x, y) + 0.5) / 5.0) * float2(w, h) / float2(CX, CY));
        float3 c = max(radiance[p], 0.0);
        c = any(isnan(c)) || any(isinf(c)) ? 0.0 : c;
        // Lamps and glints count, but not for everything.
        c /= max(1.0, dot(c, LUMA) / 20.0);
        // Not the stand-in's own light, reflected (`once`).
        float4 share = cells[SHARES + (at.y * CX + at.x) * 25 + y * 5 + x];
        float3 sample_rgb = once > 0.0 && share.y > 0.0 ? c * saturate(share.x) : c;
        sum += sample_rgb;
#ifdef STABLE_AMBIENT
        float y_sample = dot(sample_rgb, LUMA);
        if (y_sample > peak) brightest = sample_rgb;
        peak = max(peak, y_sample);
#endif
#ifdef WORLD_CACHE
        if (x==2 && y==2 && camera_valid!=0 && no_ray!=0) cells[WORLD_RGB+at.y*CX+at.x]=float4(c,1);
#endif
    }
    uint cell_id = at.y * CX + at.x;
    float raw_peak = 1.0;
#ifdef STABLE_AMBIENT
    // Only RGB is gathered. Keep the unfiltered peak in alpha so a steady
    // lamp passes in full on its second frame, even after a limited onset.
    if (no_ray != 0 && camera_valid != 0) {
        float4 meta = cells[MEAN_META];
        uint lo = asuint(meta.x), hi = asuint(meta.y);
        bool adjacent = frame_lo == lo + 1u && frame_hi == hi + uint(lo == 0xffffffffu);
        float4 prior = cells[cell_id];
        raw_peak = peak;
        if (meta.z == 1.0 && time_ms - asuint(meta.w) <= 100u &&
            length(cells[MEAN_META + 1].xyz - camera_at.xyz) < 1.25 &&
            dot(cells[MEAN_META + 3].xyz, camera_forward.xyz) > 0.95) {
            if (frame_lo == lo && frame_hi == hi) return;
            float3 rest = max(sum - brightest, 0.0);
            if (adjacent && finite1(prior.w) && peak > max(1.0, 2.0 * prior.w)
                    && peak > dot(rest, LUMA)) {
                float limit = max(1.0, 4.0 * dot(rest, LUMA) / 24.0);
                sum = rest + brightest * (limit / peak);
            }
        }
    }
#endif
    cells[cell_id] = float4(sum / 25.0, raw_peak);
#ifdef WORLD_CACHE
    if(at.x==0&&at.y==0)world_meta(WORLD_RGB_META);
#endif
}
groupshared float3 sh_mean[64];
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void mean(uint tid : SV_GroupIndex) {
    float3 acc = 0;
    for (uint i = tid; i < CELLS; i += 64) acc += cells[i].rgb;
    sh_mean[tid] = acc;
    GroupMemoryBarrierWithGroupSync();
    [unroll]
    for (uint stride = 32; stride > 0; stride >>= 1) {
        if (tid < stride) sh_mean[tid] += sh_mean[tid + stride];
        GroupMemoryBarrierWithGroupSync();
    }
    if (tid == 0) {
        float4 was = cells[CELLS];
        float3 now = sh_mean[0] / CELLS;
        float4 recent = cells[MEAN_META + 2];
        float4 meta = cells[MEAN_META];
        uint old_lo = asuint(meta.x), old_hi = asuint(meta.y);
        bool same = frame_lo == old_lo && frame_hi == old_hi;
        bool adjacent = old_lo == 0xffffffffu ? frame_lo == 0 && frame_hi == old_hi + 1
                                            : frame_lo == old_lo + 1 && frame_hi == old_hi;
        bool cut = camera_valid != 0 && meta.z == 1.0 && !same &&
            (!adjacent || length(cells[MEAN_META + 1].xyz - camera_at.xyz) >= 15.0);
#ifdef STABLE_AMBIENT
        // Only filter consecutive no-ray samples from the same camera shot.
        uint elapsed = time_ms - asuint(meta.w);
        if (no_ray != 0 && camera_valid != 0 && meta.z == 1.0 && elapsed <= 100u &&
            recent.a > 0.0 && finite3(recent.rgb) && finite3(now) && finite3(was.rgb) && was.a > 0.0 &&
            length(cells[MEAN_META + 1].xyz - camera_at.xyz) < 1.25 &&
            dot(cells[MEAN_META + 3].xyz, camera_forward.xyz) > 0.95) {
            if (same) return;
            if (adjacent && !cut) {
                // Limit a momentary dip without holding a dark scene indefinitely.
                float3 lost = max(min(recent.rgb, was.rgb) - now, 0.0);
                now += min(lost * (50.0 / (50.0 + max(elapsed, 1u))), 0.02);
            }
        }
#endif
        cells[MEAN_META + 2] = float4(now, 1.0);
        float rate = HOLD > 0.0 && dot(now, LUMA) < dot(was.rgb, LUMA) ? follow * 0.25 : follow;
        cells[CELLS] = float4(was.a > 0.0 && !cut ? lerp(was.rgb, now, rate) : now, 1.0);
        if (cut) points[POINTS_READY] = 0;
        if (camera_valid == 0 || no_ray == 0) cells[MEAN_META + 3] = 0.0;
        if (!same || meta.z == 0.0) {
            float4 previous = cells[MEAN_META + 3];
            float seconds = float(time_ms - asuint(meta.w)) * 0.001;
            float held = turn_hold(previous.w, dot(max(recent.rgb, 0.0), LUMA),
                dot(max(now, 0.0), LUMA), seconds, dot(previous.xyz, camera_forward.xyz),
                length(cells[MEAN_META + 1].xyz - camera_at.xyz),
                no_ray != 0 && camera_valid != 0 && meta.z == 1.0 && adjacent && recent.a > 0.0 && !cut);
            cells[MEAN_META + 3] = float4(camera_forward.xyz, held);
            cells[MEAN_META] = float4(asfloat(frame_lo), asfloat(frame_hi), float(camera_valid), asfloat(time_ms));
            cells[MEAN_META + 1] = camera_at;
        }
    }
}
#endif

#ifdef PLACE
#ifdef COHERENT_GATHER
groupshared float4 tile_pos[32];
groupshared float3 tile_rgb[32];
#endif
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void place(uint3 at : SV_DispatchThreadID, uint tid : SV_GroupIndex) {
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(CX, CY)), size);
    uint index = at.y * CX + at.x;
    float4 position = float4(p, p.z * p.z);
    cells[CELLS + 1 + index] = position;
#ifdef WORLD_CACHE
    if (camera_valid!=0 && no_ray!=0) {
        float3 v=camera_seen(int2((float2(at.xy)+.5)*size/float2(CX,CY)));
        cells[WORLD_POS+index]=float4(to_world(v),v.z>.15&&v.z<40?1:0);
    }
    if(at.x==0&&at.y==0)world_meta(WORLD_POS_META);
#endif
#ifdef COHERENT_GATHER
    tile_pos[tid] = position;
    tile_rgb[tid] = cells[index].rgb;
    GroupMemoryBarrierWithGroupSync();
    if ((at.x & 1u) == 0 && (at.y & 1u) == 0) {
        float4 p0 = tile_pos[tid], p1 = tile_pos[tid+1], p2 = tile_pos[tid+8], p3 = tile_pos[tid+9];
        float3 l0 = tile_rgb[tid], l1 = tile_rgb[tid+1], l2 = tile_rgb[tid+8], l3 = tile_rgb[tid+9];
        float weight = p0.w+p1.w+p2.w+p3.w;
        float3 center = (p0.xyz*p0.w+p1.xyz*p1.w+p2.xyz*p2.w+p3.xyz*p3.w)/max(weight,1e-6);
        float3 color = (l0*p0.w+l1*p1.w+l2*p2.w+l3*p3.w)/max(weight,1e-6);
        float tolerance = 0.025*center.z;
        float spread = max(max(length(p0.xyz-center),length(p1.xyz-center)),max(length(p2.xyz-center),length(p3.xyz-center)));
        float3 error = max(max(abs(l0-color),abs(l1-color)),max(abs(l2-color),abs(l3-color)));
        bool coherent = finite3(center) && finite3(color) && finite1(weight) && center.z < 200 &&
            spread <= tolerance && all(error <= max(0.0015,0.05*color));
        uint group_index = (at.y/2)*(CX/2)+at.x/2;
        cells[CLUSTER_POS+group_index] = float4(center,weight);
        cells[CLUSTER_LIGHT+group_index] = float4(color,coherent ? 1.0 : 0.0);
    }
#endif
}
#endif

#ifdef COMPACT_CELLS
groupshared uint offsets[64];
[RootSignature(RS)]
[numthreads(64,1,1)]
void compact_cells(uint tid:SV_GroupIndex) {
    uint count=0;
    [unroll]
    for(uint j=0;j<9;j++) count+=cells[CLUSTER_LIGHT+tid*9+j].w>0?1:4;
    offsets[tid]=count;
    GroupMemoryBarrierWithGroupSync();
    [unroll]
    for(uint stride=1;stride<64;stride*=2) {
        uint extra=0;
        if(tid>=stride)extra=offsets[tid-stride];
        GroupMemoryBarrierWithGroupSync();
        offsets[tid]+=extra;
        GroupMemoryBarrierWithGroupSync();
    }
    uint out_index=offsets[tid]-count;
    if(tid==63)cells[PACKED_COUNT]=float4(float(offsets[tid]),0,0,0);
    [unroll]
    for(uint j=0;j<9;j++) {
        uint idx=tid*9+j;
        float4 color=cells[CLUSTER_LIGHT+idx];
        if(color.w>0) {
            cells[PACKED_POS+out_index]=cells[CLUSTER_POS+idx];
            cells[PACKED_LIGHT+out_index]=float4(color.rgb,0);
            out_index++;
        } else {
            uint first=(idx/(CX/2))*2*CX+(idx%(CX/2))*2;
            [unroll]
            for(uint k=0;k<4;k++) {
                uint cell=first+(k/2)*CX+k%2;
                cells[PACKED_POS+out_index]=cells[CELLS+1+cell];
                cells[PACKED_LIGHT+out_index]=cells[cell];
                out_index++;
            }
        }
    }
}
#endif
#ifdef GATHER
groupshared float4 sh_cpos[128];
groupshared float3 sh_clight[128];
[RootSignature(RS)]
[numthreads(16, 8, 1)]
void gather(uint3 at : SV_DispatchThreadID, uint tid : SV_GroupIndex) {
    // The CPU can record a keep ahead of a gather that executes first.
    uint2 grid = probe_grid();
    bool valid = (cells[CELLS].a != 0.0) && (at.x < grid.x && at.y < grid.y);
    float2 size = float2(width, height);
    float3 p = valid ? seen(int2((float2(at.xy) + 0.5) * size / float2(grid)), size) : float3(0, 0, 1);
    float r2 = 0.25 + 0.0025 * p.z * p.z;
    float whole = 0;
    float3 toward = 0, light = 0, red = 0, green = 0, blue = 0;
#ifdef COHERENT_GATHER
    uint count=clamp(uint(cells[PACKED_COUNT].x),1u,CELLS);
#else
    uint count=CELLS;
#endif
    for (uint tile = 0; tile < CELLS; tile += 128) {
        uint idx = tile + tid;
#ifdef COHERENT_GATHER
        if(idx<count) {
            sh_cpos[tid]=cells[PACKED_POS+idx];
            sh_clight[tid]=cells[PACKED_LIGHT+idx].rgb;
        }
#else
        sh_cpos[tid] = cells[CELLS + 1 + idx];
        sh_clight[tid] = cells[idx].rgb;
#endif
        GroupMemoryBarrierWithGroupSync();
        if (valid && tile<count) {
            for (uint k = 0; k < min(128u,count-tile); k++) {
                float4 c=sh_cpos[k];
                float3 L=sh_clight[k];
                float3 d = c.xyz - p;
                float dd = dot(d, d);
                float w = c.w * rcp(dd + r2);
                float3 dir = d * rsqrt(dd + 0.25 * r2);
                whole += w;
                float3 moment = w * dir;
                toward += moment;
                light += w * L;
                red += L.r * moment;
                green += L.g * moment;
                blue += L.b * moment;
            }
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (!valid) {
        if (at.x == 0 && at.y == 0) points[POINTS_READY] = 0;
        return;
    }
    whole = max(whole, 1e-6);
    float inv_whole = rcp(whole);
    light *= inv_whole;
    toward *= inv_whole;
    uint at0 = (at.y * grid.x + at.x) * 3;
#ifdef PROBE_Z_CACHE
    cells[PROBE_DEPTH + at0/3] = float4(p.z,0,0,0);
#endif
    points[at0] = float4(red * inv_whole - light.r * toward, light.r);
    points[at0 + 1] = float4(green * inv_whole - light.g * toward, light.g);
    points[at0 + 2] = float4(blue * inv_whole - light.b * toward, light.b);
    // The UAV barrier after this dispatch makes the points and flag visible together.
    if (at0 == 0) points[POINTS_READY] = float4(1, float2(grid), visible_turn_hold());
}
#endif

#ifdef AIR
RWTexture3D<float3> scattered : register(u0);
// No more than a multiple of the light around: of the room as the last
// seconds showed it, and of the surface seen in this direction (towards a
// window the air outside may be as bright as the sky is). With AIR_ROOM
// (`VICTORY_AMBIENT_AIR_ROOM=1`, [`air_room_asked`]) the near air is held to the
// lesser of the room's light and the surface's in that direction, so a room
// mean raised by a menu, a lamp or the outdoors before cannot fill a dark
// interior with a milky veil (old GitHub #1395).
[RootSignature(RS)]
[numthreads(8, 8, 2)]
void clear_air(uint3 at : SV_DispatchThreadID) {
    uint w, h, d;
    scattered.GetDimensions(w, h, d);
    if (at.x >= w || at.y >= h || at.z >= d) return;
    float4 room = cells[CELLS];
    if (room.a == 0.0) return;
    float3 seen_there = local_probe((float2(at.xy) + 0.5) / float2(w, h), room.rgb);
    float far = float(at.z) / float(d);
#ifdef AIR_ROOM
    float seen_luma = max(dot(seen_there, LUMA), 0.0);
    float room_luma = min(max(dot(room.rgb, LUMA), 0.0), seen_luma);
    float cap = air * lerp(room_luma, seen_luma, far);
#else
    float cap = air * lerp(dot(room.rgb, LUMA), dot(seen_there, LUMA), far);
#endif
    float3 c = scattered[at];
    float has = dot(c, LUMA);
    if (has > cap) scattered[at] = c * (cap / has);
}
#endif

#ifdef REFLECT
RWTexture2D<float3> reflected : register(u0);
// Each texel of the reflections' image (half the picture's size): the light
// the points around send along the reflected direction, as `raise` takes it
// along the normal; `level` is the share, `constant` the share of the
// title's sky kept, made no brighter than that.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void reflect_light(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    reflected.GetDimensions(w, h);
    if (at.x >= w || at.y >= h) return;
    if (cells[CELLS].a == 0.0 || points[POINTS_READY].x == 0.0) return;
    float2 size = float2(width, height);
    int2 p = int2((float2(at.xy) + 0.5) * size / float2(w, h));
    float3 c = seen(p, size);
    // Nothing is reflected by the sky.
    if (c.z >= 999.0) return;
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 normal = cross(dy, dx);
    if (!finite3(normal) || dot(normal, normal) <= 1e-16) return;
    float3 n = normalize(normal);
    if (dot(n, c) > 0.0) n = -n;
    float3 v = normalize(c);
    float3 ray = v - 2.0 * dot(v, n) * n;
    uint2 grid = ready_grid();
    float2 g = (float2(p) + 0.5) / size * float2(grid) - 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(grid) - 1);
        float z = seen(int2((float2(q) + 0.5) * size / float2(grid)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        float wgt = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * grid.x + q.x) * 3;
        sr += wgt * points[at0];
        sg += wgt * points[at0 + 1];
        sb += wgt * points[at0 + 2];
        sum += wgt;
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    // Radiance from the first moments: three times the direction's share
    // for an even spread of directions, a little less for a smooth image.
    float3 found = all + 2.0 * float3(dot(sr.xyz, ray), dot(sg.xyz, ray), dot(sb.xyz, ray)) / sum;
    found = clamp(found, 0.1 * all, 3.0 * all);
    found = lerp(found, cells[CELLS].rgb, MEAN_SHARE) * level;
    found = any(isnan(found)) || any(isinf(found)) ? 0.0 : max(found, 0.0);
    reflected[at.xy] = mix_specular(found, reflected[at.xy], constant);
}
#endif

#ifdef BOUND
RWTexture2D<float3> reflected : register(u0);
groupshared float bound_held;
// The same image where the scene's depth was not among the program's tables
// (no point, no normal, so no reflected direction): each texel takes the
// light the points around the surface seen there hold, whatever its
// direction, and the room's slow mean before any point was gathered.
// `level` and `constant` as above.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void bound_light(uint3 at : SV_DispatchThreadID, uint tid : SV_GroupIndex) {
    if (tid == 0) bound_held = visible_turn_hold();
    GroupMemoryBarrierWithGroupSync();
    uint w, h;
    reflected.GetDimensions(w, h);
    if (at.x >= w || at.y >= h) return;
    float3 found = stable_miss(cells[CELLS], cells[MEAN_META + 2], level);
    if (no_ray != 0) {
        float limit = dot(found, LUMA) * 1.25;
        found = max(found, min(bound_held * max(level, 0.0), limit));
    } else {
        found = max(found, bound_held * max(level, 0.0));
    }
#ifdef WORLD_BOUND
    uint2 q=min(uint2((float2(at.xy)+.5)*float2(TX,TY)/float2(w,h)),uint2(TX-1,TY-1));
    float4 extra=cells[WORLD_RESULT+q.y*TX+q.x];
    if(extra.w>0 && finite4(extra) && any(extra.rgb>0)) {
        float z=camera_seen(int2((float2(at.xy)+.5)*float2(width,height)/float2(w,h))).z;
        float compatible=1.0-smoothstep(.04,.12,abs(z-extra.w)/max(z,.01));
        found+=extra.rgb*compatible*max(level,0.0);
    }
#endif
#ifdef BOUND_SKY
    reflected[at.xy] = mix_specular(found, reflected[at.xy], constant);
#else
    reflected[at.xy] = found;
#endif
}
#endif

#ifdef RAISE
RWTexture2D<uint> light : register(u0);
#ifndef AO_TAPS
#define AO_TAPS 12
#endif
#if AO_TAPS == 6
static const float2 AO_OFFSETS[6] = {
    float2(0.2886751346, 0.0000000000),
    float2(-0.3686844390, 0.3377451471),
    float2(0.0564330626, -0.6430256419),
    float2(0.4647028560, 0.6061225857),
    float2(-0.8527868937, -0.1508459939),
    float2(0.8078341916, -0.5138779871)
};
#elif AO_TAPS == 8
static const float2 AO_OFFSETS[8] = {
    float2(0.2500000000, 0.0000000000),
    float2(-0.3192900902, 0.2924958774),
    float2(0.0488724659, -0.5568765411),
    float2(0.4024444785, 0.5249175570),
    float2(-0.7385351140, -0.1306364628),
    float2(0.6996049319, -0.4450313913),
    float2(-0.2340041582, 0.8704838045),
    float2(-0.4462713077, -0.8592682468)
};
#else
static const float2 AO_OFFSETS[12] = {
    float2(0.2041241452, 0.0000000000),
    float2(-0.2606992121, 0.2388219437),
    float2(0.0399039924, -0.4546878102),
    float2(0.3285948361, 0.4285931641),
    float2(-0.6030114935, -0.1066636711),
    float2(0.5712246176, -0.3633672655),
    float2(-0.1910626154, 0.7107473135),
    float2(-0.3643801251, -0.7015889996),
    float2(0.7905572032, 0.2887085760),
    float2(-0.8224417843, 0.3394940030),
    float2(0.3964696782, -0.8472377436),
    float2(0.2929848062, 0.9340734643)
};
#endif
float3 unpack(uint v) {
#ifdef FAST_RESOLVE
    float scale = asfloat((103u + (v >> 27)) << 23);
#else
    float scale = exp2(float(v >> 27) - 24.0);
#endif
    return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * scale;
}
uint pack(float3 c) {
    c = finite3(c) ? clamp(c, 0.0, 65408.0) : 0.0;
    float top = max(c.r, max(c.g, c.b));
#ifdef FAST_RESOLVE
    uint e = uint(clamp(int((asuint(top) >> 23) & 255u) - 111, 0, 31));
    float scale = asfloat((151u - e) << 23);
    if (top * scale >= 511.5) { e = min(e + 1, 31u); scale = asfloat((151u - e) << 23); }
#else
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
#endif
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9) | (m.b << 18) | (uint(e) << 27);
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void raise_without_depth(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height || no_ray == 0) return;
    float4 room = cells[CELLS], recent = cells[MEAN_META + 2];
    float4 meta = cells[MEAN_META];
    uint lo = asuint(meta.x), hi = asuint(meta.y);
    bool same = frame_lo == lo && frame_hi == hi;
    bool adjacent = lo == 0xffffffffu ? frame_lo == 0 && frame_hi == hi + 1
                                        : frame_lo == lo + 1 && frame_hi == hi;
    if (!(room.a > 0.0 && recent.a > 0.0) || !finite3(room.rgb) || !finite3(recent.rgb)
        || !(same || adjacent) || time_ms - asuint(meta.w) > 1000u) return;
    float3 observed = min(max(room.rgb, 0.0), max(recent.rgb, 0.0));
    float luminance = dot(observed, LUMA);
    float adaptive = FLOOR > 0.0 ? min(FLOOR, max(min(FLOOR, 0.01), luminance * 0.25)) : 0.0;
    float3 estimate = cap_luma(max(observed * (0.35 * level), adaptive * float3(1.0, 0.96, 0.92)), 0.15);
    int2 p = int2(at.xy);
    float3 was = unpack(light[p]);
    light[p] = pack(max(was, estimate));
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void raise(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    float3 c = seen(p, size);
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    // How open it is (as in beloooo's cd9f78ce).
    float open = 1.0;
    float px = min(radius * size.y / (2.0 * tan_y * c.z), 128.0);
    float noise = frac(52.9829189 * frac(dot(float2(p), float2(0.06711056, 0.00583715))));
    if (strength > 0.0 && px >= 1.5 && c.z < 400.0) {
        float sum = 0.0;
        const int N = AO_TAPS;
        float si, co;
        sincos(noise * 6.2831853, si, co);
        [unroll]
        for (int i = 0; i < N; i++) {
            float2 v0 = AO_OFFSETS[i];
            float2 o = float2(co * v0.x - si * v0.y, si * v0.x + co * v0.y) * px;
            float3 v = seen(p + int2(round(o)), size) - c;
            float vv = dot(v, v);
            float over = dot(v, n) - 0.004 * c.z - 0.005;
            #ifdef FAST_RESOLVE
            sum += max(over, 0.0) * rsqrt(vv + 1e-6) * saturate(1.0 - vv / (radius * radius));
#else
            sum += max(over, 0.0) / sqrt(vv + 1e-6) * saturate(1.0 - vv / (radius * radius));
#endif
        }
        open = max(saturate(1.0 - strength * 2.0 * sum / N), 0.55);
    }
    open = isnan(open) || isinf(open) ? 1.0 : saturate(open);
    float3 found;
    if (constant > 0.0) {
        found = float3(1.0, 0.98, 0.94) * constant * open;
        light[p] = pack(found);
        return;
    }
    // Preserve the title's light until a keep and gather have executed.
    if (cells[CELLS].a == 0.0 || points[POINTS_READY].x == 0.0) return;
    // Between the four points around, those at its own depth first; which
    // four is dithered a little.
    uint2 grid = ready_grid();
    float2 g = (float2(p) + 0.5) / size * float2(grid) - 0.5 + (noise - 0.5) * 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0, sg = 0, sb = 0;
    float4 traced = 0;
    bool trace_valid = hybrid != 0 && history_valid() && all(grid == uint2(TX, TY));
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(grid) - 1);
        #ifdef PROBE_Z_CACHE
        float z = cells[PROBE_DEPTH + q.y * grid.x + q.x].x;
#else
        float z = seen(int2((float2(q) + 0.5) * size / float2(grid)), size).z;
#endif
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        float w = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * grid.x + q.x) * 3;
        sr += w * points[at0];
        sg += w * points[at0 + 1];
        sb += w * points[at0 + 2];
        if (trace_valid) {
            float relative_depth = abs(z - c.z) / max(c.z, 1e-6);
            float compatible = 1.0 - smoothstep(0.03, 0.10, relative_depth);
            float4 ray = cells[TRACE + q.y * TX + q.x];
            if (finite4(ray)) traced += w * compatible * ray;
        }
        sum += w;
    }
    float3 total_light = float3(sr.w, sg.w, sb.w) / sum;
    found = total_light + 1.2 * float3(dot(sr.xyz, n), dot(sg.xyz, n), dot(sb.xyz, n)) / sum;
    found = clamp(found, 0.2 * total_light, 2.5 * total_light);
    float3 room = cells[CELLS].rgb;
    room = any(isnan(room)) || any(isinf(room)) ? 0.0 : max(room, 0.0);
    float3 room_light = no_ray != 0 ? min(room, max(found, 0.0)) : room;
    found = lerp(found, room_light, MEAN_SHARE) * level * open;
    if (trace_valid) {
        traced /= max(sum, 1e-6);
        found = blend_trace(found, traced, level * open);
    }
    // Indoor dark-scene safety floor: when no direct light/sun is visible on screen
    // (e.g., interior cutscene close-ups), screen-space radiance decays toward 0.
    // Keep a gentle room-tinted GI floor (modulated by depth AO `open`) so faces
    // and rooms never collapse to pitch black, while bright outdoors (found >> 1.0)
    // stays completely untouched.
    float3 floor_tint = float3(1.0, 0.96, 0.92);
    float room_luma = dot(room, LUMA);
    room_luma = isnan(room_luma) || isinf(room_luma) ? 0.0 : room_luma;
    if (room_luma > 1e-4) {
        float3 room_chroma = clamp(room / room_luma, 0.65, 1.45);
        floor_tint = lerp(floor_tint, room_chroma, 0.35);
    }
    // Minimal non-RT dark-cutscene safety floor: scales proportionally with
    // `room_luma` (capped at `FLOOR`, default 0.15) with a tiny 0.01 minimum so
    // pitch-black non-RT interior cutscenes never collapse to 0.0, while daytime,
    // indoor, and night lighting retain their scene-dependent variation.
    float adaptive_floor = (FLOOR > 0.0)
        ? min(FLOOR, max(min(FLOOR, 0.01), room_luma * 0.25))
        : 0.0;
    float3 floor_light = floor_tint * (adaptive_floor * open);
    if (no_ray != 0) floor_light = max(floor_light, points[POINTS_READY].w * level * open);
#ifdef TINTED_FILL
    // Keep the safety floor in luminance without whitening warm or cool bounce.
    if (no_ray != 0 && !any(isnan(found)) && !any(isinf(found))) {
        found = max(found, 0.0);
        float missing = saturate(1.0 - dot(found, LUMA) / max(dot(floor_light, LUMA), 1e-6));
        found = lerp(max(found, floor_light), found + missing * floor_light, 0.65);
    } else
#endif
    {
        found = (isnan(found) || isinf(found)) ? floor_light : max(found, floor_light);
    }
    float3 was = unpack(light[p]);
    was = (isnan(was) || isinf(was)) ? 0.0 : max(was, 0.0);
    // Magenta/violet garbage the probes' memory held (green far under red and
    // blue): dropped, as VIctory-Belobug-AMD does (ambient.rs, "Filter magenta
    // garbage probes"). Seen on an RTX 5080 as a purple-blue glow on a lit
    // sheet of paper in the prison cell; not an AMD-only fault.
    if (was.g < 0.5 * min(was.r, was.b) && max(was.r, was.b) > 0.02) was = 0.0;
    // And the bluer kind of it (blue over 2.5x green and over red): left as
    // a faint violet by the line above. The sky's light keeps green above
    // 0.4x blue, sunsets keep blue low, so neither is touched.
    if (was.b > 2.5 * was.g && was.b > was.r && was.b > 0.02) was = 0.0;
    if (chroma_scrub != 0) {
        // Opt-in chromatic probe-garbage scrub (`VICTORY_AMBIENT_CHROMA_SCRUB=1`):
        // acid-green (> 2.5x max(r, b)) and electric-cyan (r < 0.35 * min(g, b))
        // spikes left by unbuilt/stale screen probes on thin foliage edges.
        // Daylight, blue sky, coastal/deep water tones, warm sunset/lamp light,
        // and natural foliage bounce stay within these channel ratios.
        if (was.g > 2.5 * max(was.r, was.b) && was.g > 0.02) was = 0.0;
        if (was.r < 0.35 * min(was.g, was.b) && max(was.g, was.b) > 0.02) was = 0.0;
    }
    // What the program left counts as far as it can be true: the sky's light
    // outdoors, not the blocks of other memory.
    was = limit_probe_light(was, found, most, no_ray);
    // Never under `least` times the estimate (1 without rays; the band's with them).
    float3 now = max(was, found * least);
    light[p] = pack(now);
    if (once > 0.0) {
        // At the places the next keep reads, the share of the light that is
        // the title's own.
        float2 gc = (float2(p) + 0.5) / size * float2(CX, CY);
        uint2 cell = min(uint2(gc), uint2(CX - 1, CY - 1));
        uint2 k = min(uint2((gc - float2(cell)) * 5.0), uint2(4, 4));
        uint2 q = uint2((float2(cell) + (float2(k) + 0.5) / 5.0) * size / float2(CX, CY));
        if (q.x == uint(p.x) && q.y == uint(p.y)) {
            float share = dot(was, LUMA) / max(dot(now, LUMA), 1e-6);
            cells[SHARES + (cell.y * CX + cell.x) * 25 + k.y * 5 + k.x] = float4(share, 1.0, 0.0, 0.0);
        }
    }
}
#endif
