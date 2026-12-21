#version 400 core

uniform vec3 u_sky_color;
uniform vec3 u_horizon_color;

in vec3 v_direction;
out vec4 frag_color;

void main() {
    float horizon = clamp(v_direction.y * 0.5 + 0.5, 0.0, 1.0);
    frag_color = vec4(mix(u_horizon_color, u_sky_color, horizon), 1.0);
}
