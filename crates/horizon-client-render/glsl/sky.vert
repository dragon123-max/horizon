#version 400 core

layout(location = 0) in vec3 position;
uniform mat4 u_view_projection;

out vec3 v_direction;

void main() {
    v_direction = position;
    gl_Position = u_view_projection * vec4(position, 1.0);
}
