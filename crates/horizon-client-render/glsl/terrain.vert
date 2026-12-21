#version 400 core

layout(location = 0) in uvec2 packed_vertex;

uniform mat4 u_mvp;
uniform vec3 u_chunk_origin;

out vec2 v_uv;
out vec4 v_light;

void main() {
    uint w0 = packed_vertex.x;
    uint w1 = packed_vertex.y;
    vec3 local_position = vec3(float(w0 & 31u),
                               float((w0 >> 5u) & 31u),
                               float((w0 >> 10u) & 31u));
    uint uv_u = w1 & 255u;
    uint uv_v = (w1 >> 8u) & 255u;
    uint light = (w1 >> 24u) & 255u;
    v_uv = vec2(float(uv_u) / 255.0, float(uv_v) / 255.0);
    float sky = float(light & 15u) / 15.0;
    float block = float((light >> 4u) & 15u) / 15.0;
    v_light = vec4(sky, block, 0.0, 1.0);
    gl_Position = u_mvp * vec4(u_chunk_origin + local_position, 1.0);
}
