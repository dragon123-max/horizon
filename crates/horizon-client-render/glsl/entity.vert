#version 400 core

layout(location = 0) in vec3 position;
layout(location = 1) in vec3 normal;
layout(location = 2) in vec2 uv;

uniform mat4 u_mvp;

out vec2 v_uv;
out float v_diffuse;

void main() {
    v_uv = uv;
    v_diffuse = 0.4 + 0.6 * max(dot(normalize(normal), normalize(vec3(0.3, 1.0, 0.6))), 0.0);
    gl_Position = u_mvp * vec4(position, 1.0);
}
