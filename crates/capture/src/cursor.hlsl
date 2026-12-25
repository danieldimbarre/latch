// Draws the cursor into the viewport. Its colours are multiplied by its alpha
// already, so both edges and scaling come out right.

Texture2D<float4> shape : register(t0);
SamplerState between : register(s0);

cbuffer Plane : register(b0) {
    // Turns red, green, blue and alpha into the channels of the plane.
    row_major float4x4 colours;
};

struct Corner {
    float4 at : SV_Position;
    float2 in_shape : TEXCOORD;
};

// One triangle that covers the whole viewport.
Corner vertex(uint n : SV_VertexID) {
    Corner corner;
    corner.in_shape = float2(n << 1 & 2, n & 2);
    corner.at = float4(corner.in_shape * float2(2, -2) + float2(-1, 1), 0, 1);
    return corner;
}

float4 pixel(Corner corner) : SV_Target {
    return mul(colours, shape.Sample(between, corner.in_shape));
}
