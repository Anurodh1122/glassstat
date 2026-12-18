Texture2D<float4> src : register(t0);
SamplerState samp : register(s1);

struct FragmentInput_down {
    float4 pos_4 : SV_Position;
};

struct FragmentInput_across {
    float4 pos_5 : SV_Position;
};

struct FragmentInput_along {
    float4 pos_6 : SV_Position;
};

uint2 NagaDimensions2D(Texture2D<float4> tex)
{
    uint4 ret;
    tex.GetDimensions(0, ret.x, ret.y, ret.z);
    return ret.xy;
}

float4 gauss(float2 pos_3, float2 step_)
{
    float4 sum = (0.0).xxxx;
    float total = 0.0;
    int i_1 = int(-10);

    float2 size = float2(NagaDimensions2D(src));
    bool loop_init = true;
    [loop] while(true) {
        if (!loop_init) {
            int _e38 = i_1;
            i_1 = asint(asuint(_e38) + asuint(int(1)));
        }
        loop_init = false;
        int _e12 = i_1;
        if ((_e12 <= int(10))) {
        } else {
            break;
        }
        {
            int _e15 = i_1;
            int _e16 = i_1;
            float w = exp((-(float(asint(asuint(_e15) * asuint(_e16)))) / 50.0));
            float4 _e23 = sum;
            int _e26 = i_1;
            float4 _e32 = src.SampleLevel(samp, ((pos_3 + (step_ * float(_e26))) / size), 0.0);
            sum = (_e23 + (w * _e32));
            float _e35 = total;
            total = (_e35 + w);
        }
    }
    float4 _e40 = sum;
    float _e41 = total;
    return (_e40 / (_e41).xxxx);
}

float4 vs(uint i : SV_VertexID) : SV_Position
{
    float2 p = float2(float(((i << 1u) & 2u)), float((i & 2u)));
    return float4(((p * 2.0) - (1.0).xx), 0.0, 1.0);
}

float4 down(FragmentInput_down fragmentinput_down) : SV_Target0
{
    float4 pos = float4(fragmentinput_down.pos_4.xyz, 1.0 / fragmentinput_down.pos_4.w);
    float2 size_1 = float2(NagaDimensions2D(src));
    float2 uv = ((pos.xy * 4.0) / size_1);
    float2 d = ((1.0).xx / size_1);
    float4 _e15 = src.SampleLevel(samp, (uv + d), 0.0);
    float4 _e20 = src.SampleLevel(samp, (uv - d), 0.0);
    float4 _e30 = src.SampleLevel(samp, (uv + float2(d.x, -(d.y))), 0.0);
    float4 _e40 = src.SampleLevel(samp, (uv + float2(-(d.x), d.y)), 0.0);
    return (0.25 * (((_e15 + _e20) + _e30) + _e40));
}

float4 across(FragmentInput_across fragmentinput_across) : SV_Target0
{
    float4 pos_1 = float4(fragmentinput_across.pos_5.xyz, 1.0 / fragmentinput_across.pos_5.w);
    const float4 _e5 = gauss(pos_1.xy, float2(1.0, 0.0));
    return _e5;
}

float4 along(FragmentInput_along fragmentinput_along) : SV_Target0
{
    float4 pos_2 = float4(fragmentinput_along.pos_6.xyz, 1.0 / fragmentinput_along.pos_6.w);
    const float4 _e5 = gauss(pos_2.xy, float2(0.0, 1.0));
    return _e5;
}
