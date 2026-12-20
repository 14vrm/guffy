// Legacy #178. One clear per tile, independent of the device wave width.
RWTexture2D<uint> tiles : register(u0, space2);

[numthreads(64, 1, 1)]
void main(uint3 tile : SV_GroupID, uint index : SV_GroupIndex) {
    if (index != 0 || tile.z != 0) return;
    uint2 size;
    tiles.GetDimensions(size.x, size.y);
    if (all(tile.xy < size)) tiles[tile.xy] = 0;
}
