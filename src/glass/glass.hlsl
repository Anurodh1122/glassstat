struct Slab {
    float4 rect;
    float4 style;
    float4 color;
};

struct Globals {
    float2 size;
    float2 origin;
    float2 screen;
    float hover;
    float count;
    float live;
    float scale;
    float apple;
    int _pad8_0;
    float4 look[5];
    Slab slabs[96];
};

struct PillOut {
    float3 under;
    int _pad1_0;
    float3 c;
    float cover;
};

static const float AA_PX = 1.5;
static const float BAR_AMB = 0.295;
static const float BAR_AMB_W = 24.0;
static const float BAR_AMB_GAIN = 0.755;
static const float BAR_RIM = 0.134;
static const float BAR_SPEC = 0.141;
static const float3 SELECT_TINT = float3(0.039215688, 0.54509807, 0.98039216);
static const float LABEL_DIM = 0.973;
static const float3 HELD_TINT = float3(0.19215687, 0.7529412, 0.99215686);
static const float BAR_BLUR = 0.5;
static const float REST_BLUR = 3.17;
static const float REST_SAT = 2.12;
static const float REST_GAIN = 0.853;
static const float REST_LIFT = -0.0485;
static const float CONTENT_RIM = 0.0;
static const float LENS_BAND = 12.305;
static const float LENS_BEND = 0.788;
static const float LENS_FALL = 4.848;
static const float LENS_SHR_X = 5.158;
static const float LENS_SHR_Y = 5.603;
static const float LENS_OVAL = 0.465;
static const float LENS_TWIST = 4.489;
static const float LENS_TWIST_BAND = 11.69;
static const float KNOB_GAIN = 0.832;
static const float KNOB_LIFT = 0.09;
static const float SLIDER_SHR_X = 0.184;
static const float SLIDER_SHR_Y = 0.0;
static const float PILL_SHR_X = 2.543;
static const float PILL_SHR_Y = 4.637;
static const float PILL_OVAL = 0.0;
static const float PILL_BAND = 6.513;
static const float PILL_BEND = 0.955;
static const float PILL_FALL = 1.0;
static const float PILL_SOFT = 0.525;
static const float PILL_DISP = 0.0;
static const float PILL_ZOOM_FADE = 30.0;
static const float PILL_REACH = 0.0;
static const float PILL_IRIS = 0.0;
static const float PILL_ZOOM = 1.0;
static const float PILL_GAIN = 0.987;
static const float PILL_LIFT = 0.074;
static const float LENS_INNER = 0.231;
static const float LENS_INNER_W = 9.026;
static const float LENS_INNER_DIR = 0.667;
static const float KNOB_RIM = 0.597;
static const float KNOB_SPEC = 0.716;
static const float PILL_RIM = 0.57;
static const float PILL_SPEC = 0.259;

cbuffer G : register(b0) { Globals G; }
Texture2D<float4> wall : register(t1);
static uint2 naga_wall_size;
Texture2D<float4> frosted : register(t2);
Texture2D<float4> labels : register(t3);
SamplerState samp : register(s4);
static float blur_radius = 0.5;
static float through_lens = 0.0;
static float3 ink_tint = float3(0.039215688, 0.54509807, 0.98039216);

struct FragmentInput_fs {
    float4 pos_1 : SV_Position;
};

uint2 NagaDimensions2D(Texture2D<float4> tex)
{
    uint4 ret;
    tex.GetDimensions(0, ret.x, ret.y, ret.z);
    return ret.xy;
}

float2 wallUV(float2 p)
{
    float2 tex = float2(naga_wall_size);
    float _e6 = G.live;
    if ((_e6 > 0.5)) {
        float2 _e11 = G.size;
        return ((p + (0.5 * (tex - _e11))) / tex);
    }
    float _e20 = G.screen.x;
    float _e26 = G.screen.y;
    float scale = max((_e20 / tex.x), (_e26 / tex.y));
    float2 _e32 = G.origin;
    float2 _e36 = G.screen;
    return ((((_e32 + p) - (0.5 * _e36)) / (tex * scale)) + (0.5).xx);
}

float3 sdBox(float2 p_1, float2 half_, float r, float K)
{
    float sd = (float)0;
    float2 g = (float2)0;
    bool local_1 = (bool)0;

    float2 q_4 = ((abs(p_1) - half_) + (r).xx);
    if ((q_4.x > 0.0)) {
        local_1 = (q_4.y > 0.0);
    } else {
        local_1 = false;
    }
    bool _e19 = local_1;
    if (_e19) {
        float m_1 = pow((pow(q_4.x, K) + pow(q_4.y, K)), (1.0 / K));
        sd = (m_1 - r);
        g = normalize(pow((q_4 / (m_1).xx), ((K - 1.0)).xx));
    } else {
        if ((q_4.x > q_4.y)) {
            sd = (q_4.x - r);
            g = float2(1.0, 0.0);
        } else {
            sd = (q_4.y - r);
            g = float2(0.0, 1.0);
        }
    }
    float _e49 = sd;
    float2 _e50 = g;
    return float3(_e49, (_e50 * ((p_1 >= (0.0).xx) ? (1.0).xx : (-1.0).xx)));
}

float3 backdrop(float2 p_2, float frostMix)
{
    const float2 _e2 = wallUV(p_2);
    float4 _e6 = wall.SampleLevel(samp, _e2, 0.0);
    float3 a = _e6.xyz;
    float4 _e11 = frosted.SampleLevel(samp, _e2, 0.0);
    float3 b = _e11.xyz;
    return lerp(a, b, frostMix);
}

float lumaOf(float3 c_1)
{
    return dot(c_1, float3(0.2126, 0.7152, 0.0722));
}

float3 sharp(float2 p_3)
{
    const float2 _e3 = wallUV(p_3);
    float4 _e5 = wall.SampleLevel(samp, _e3, 0.0);
    return _e5.xyz;
}

float3 soft(float2 p_4, float sigma)
{
    float3 sum = (0.0).xxx;
    float all_ = 0.0;
    int y = int(-4);
    int x = (int)0;

    if ((sigma < 0.35)) {
        const float3 _e4 = sharp(p_4);
        return _e4;
    }
    bool loop_init = true;
    [loop] while(true) {
        if (!loop_init) {
            int _e43 = y;
            y = asint(asuint(_e43) + asuint(int(1)));
        }
        loop_init = false;
        int _e12 = y;
        if ((_e12 <= int(4))) {
        } else {
            break;
        }
        {
            x = int(-4);
            bool loop_init_1 = true;
            [loop] while(true) {
                if (!loop_init_1) {
                    int _e40 = x;
                    x = asint(asuint(_e40) + asuint(int(1)));
                }
                loop_init_1 = false;
                int _e17 = x;
                if ((_e17 <= int(4))) {
                } else {
                    break;
                }
                {
                    int _e20 = x;
                    int _e22 = y;
                    float2 o = (float2(float(_e20), float(_e22)) * 0.55);
                    float w_1 = exp((-0.5 * dot(o, o)));
                    float3 _e31 = sum;
                    const float3 _e34 = sharp((p_4 + (o * sigma)));
                    sum = (_e31 + (w_1 * _e34));
                    float _e37 = all_;
                    all_ = (_e37 + w_1);
                }
            }
        }
    }
    float3 _e45 = sum;
    float _e46 = all_;
    return (_e45 / (_e46).xxx);
}

typedef float ret_Constructarray16_float_[16];
ret_Constructarray16_float_ Constructarray16_float_(float arg0, float arg1, float arg2, float arg3, float arg4, float arg5, float arg6, float arg7, float arg8, float arg9, float arg10, float arg11, float arg12, float arg13, float arg14, float arg15) {
    float ret[16] = { arg0, arg1, arg2, arg3, arg4, arg5, arg6, arg7, arg8, arg9, arg10, arg11, arg12, arg13, arg14, arg15 };
    return ret;
}

typedef float ret_Constructarray4_array16_float__[4][16];
ret_Constructarray4_array16_float__ Constructarray4_array16_float__(float arg0[16], float arg1[16], float arg2[16], float arg3[16]) {
    float ret[4][16] = { arg0, arg1, arg2, arg3 };
    return ret;
}

typedef float ret_Constructarray4_float_[4];
ret_Constructarray4_float_ Constructarray4_float_(float arg0, float arg1, float arg2, float arg3) {
    float ret[4] = { arg0, arg1, arg2, arg3 };
    return ret;
}

uint naga_f2u32(float value) {
    return uint(clamp(value, 0.0, 4294967000.0));
}

float toneOf(float y_1, float side)
{
    float t[4][16] = Constructarray4_array16_float__(Constructarray16_float_(32.0, 48.0, 64.0, 79.0, 93.0, 106.0, 118.0, 129.0, 139.0, 148.0, 157.0, 164.0, 171.0, 176.0, 181.0, 185.0), Constructarray16_float_(32.0, 48.0, 63.0, 77.0, 90.0, 102.0, 114.0, 124.0, 133.0, 141.0, 148.0, 154.0, 158.0, 162.0, 164.0, 166.0), Constructarray16_float_(32.0, 47.0, 62.0, 76.0, 88.0, 100.0, 111.0, 120.0, 128.0, 135.0, 141.0, 145.0, 148.0, 150.0, 151.0, 150.0), Constructarray16_float_(32.0, 47.0, 61.0, 75.0, 88.0, 99.0, 110.0, 119.0, 127.0, 134.0, 139.0, 143.0, 146.0, 147.0, 148.0, 146.0));
    float at[4] = Constructarray4_float_(64.0, 84.0, 100.0, 110.0);
    uint k = 0u;
    bool local_2 = (bool)0;

    [loop] while(true) {
        uint _e80 = k;
        if ((_e80 < 2u)) {
            uint _e85 = k;
            float _e89 = at[min(uint((_e85 + 1u)), 3u)];
            local_2 = (side > _e89);
        } else {
            local_2 = false;
        }
        bool _e92 = local_2;
        if (_e92) {
        } else {
            break;
        }
        {
            uint _e94 = k;
            k = (_e94 + 1u);
        }
    }
    uint _e96 = k;
    float _e98 = at[min(uint(_e96), 3u)];
    uint _e100 = k;
    float _e104 = at[min(uint((_e100 + 1u)), 3u)];
    uint _e105 = k;
    float _e107 = at[min(uint(_e105), 3u)];
    float between = clamp(((side - _e98) / (_e104 - _e107)), 0.0, 1.0);
    float v = clamp((y_1 * 15.0), 0.0, 14.9999);
    uint j_1 = naga_f2u32(v);
    float f = (v - float(j_1));
    uint _e121 = k;
    float _e124 = t[min(uint(_e121), 3u)][min(uint(j_1), 15u)];
    uint _e125 = k;
    float _e130 = t[min(uint(_e125), 3u)][min(uint((j_1 + 1u)), 15u)];
    uint _e132 = k;
    float _e137 = t[min(uint((_e132 + 1u)), 3u)][min(uint(j_1), 15u)];
    uint _e138 = k;
    float _e145 = t[min(uint((_e138 + 1u)), 3u)][min(uint((j_1 + 1u)), 15u)];
    return lerp(lerp(_e124, _e130, f), lerp(_e137, _e145, f), between);
}

typedef float ret_Constructarray20_float_[20];
ret_Constructarray20_float_ Constructarray20_float_(float arg0, float arg1, float arg2, float arg3, float arg4, float arg5, float arg6, float arg7, float arg8, float arg9, float arg10, float arg11, float arg12, float arg13, float arg14, float arg15, float arg16, float arg17, float arg18, float arg19) {
    float ret[20] = { arg0, arg1, arg2, arg3, arg4, arg5, arg6, arg7, arg8, arg9, arg10, arg11, arg12, arg13, arg14, arg15, arg16, arg17, arg18, arg19 };
    return ret;
}

typedef float ret_Constructarray10_float_[10];
ret_Constructarray10_float_ Constructarray10_float_(float arg0, float arg1, float arg2, float arg3, float arg4, float arg5, float arg6, float arg7, float arg8, float arg9) {
    float ret[10] = { arg0, arg1, arg2, arg3, arg4, arg5, arg6, arg7, arg8, arg9 };
    return ret;
}

typedef float ret_Constructarray2_float_[2];
ret_Constructarray2_float_ Constructarray2_float_(float arg0, float arg1) {
    float ret[2] = { arg0, arg1 };
    return ret;
}

float edgeLight(float d3_, float2 n, bool clear)
{
    float q[20] = Constructarray20_float_(0.4564, -0.03284, 1.00677, -0.30586, 0.02974, 0.05517, 0.01396, -0.06254, -0.02377, -0.01213, 0.01719, -0.02205, 0.05737, -0.03661, 0.00322, -0.0011, 0.01158, -0.01885, -0.00934, -9e-5);
    float l[10] = Constructarray10_float_(-0.09983, 0.00843, -0.3913, 0.01451, 0.18104, 0.00877, -0.00172, -0.04514, -0.01471, -0.01173);
    float widths[4] = Constructarray4_float_(1.0, 3.0, 9.0, 30.0);
    float c_2 = 0.0;
    uint k_1 = 0u;
    float at_1[2] = Constructarray2_float_(0.5, 2.8);
    float wide[2] = Constructarray2_float_(1.0, 1.6);
    uint k_2 = 0u;

    if (clear) {
        q = Constructarray20_float_(0.55182, -0.00851, 1.04435, -0.12296, 0.01393, 0.05433, 0.0022, 0.01895, -0.1131, 0.02271, 0.06988, 0.00132, 0.01866, -0.06123, -0.00964, 0.01917, 7e-5, -0.02744, -0.02284, 0.0015);
        l = Constructarray10_float_(-0.08605, -0.00587, -0.29928, -0.08668, 0.10994, 0.01258, -0.00431, -0.04008, -0.01761, -0.06203);
    }
    bool loop_init_2 = true;
    [loop] while(true) {
        if (!loop_init_2) {
            uint _e132 = k_1;
            k_1 = (_e132 + 1u);
        }
        loop_init_2 = false;
        uint _e79 = k_1;
        if ((_e79 < 4u)) {
        } else {
            break;
        }
        {
            uint _e82 = k_1;
            uint j_2 = (_e82 * 5u);
            float _e85 = c_2;
            uint _e87 = k_1;
            float _e89 = widths[min(uint(_e87), 3u)];
            float _e93 = q[min(uint(j_2), 19u)];
            float _e97 = q[min(uint((j_2 + 1u)), 19u)];
            float _e104 = q[min(uint((j_2 + 2u)), 19u)];
            float _e113 = q[min(uint((j_2 + 3u)), 19u)];
            float _e121 = q[min(uint((j_2 + 4u)), 19u)];
            c_2 = (_e85 + (exp((-(d3_) / _e89)) * ((((_e93 + (_e97 * n.y)) + ((_e104 * n.y) * n.y)) + (_e113 * abs(n.x))) + (((_e121 * n.x) * n.x) * n.y))));
        }
    }
    bool loop_init_3 = true;
    [loop] while(true) {
        if (!loop_init_3) {
            uint _e204 = k_2;
            k_2 = (_e204 + 1u);
        }
        loop_init_3 = false;
        uint _e144 = k_2;
        if ((_e144 < 2u)) {
        } else {
            break;
        }
        {
            uint _e147 = k_2;
            uint j_3 = (_e147 * 5u);
            uint _e150 = k_2;
            float _e152 = at_1[min(uint(_e150), 1u)];
            uint _e154 = k_2;
            float _e156 = wide[min(uint(_e154), 1u)];
            float x_5 = ((d3_ - _e152) / _e156);
            float _e158 = c_2;
            float _e163 = l[min(uint(j_3), 9u)];
            float _e167 = l[min(uint((j_3 + 1u)), 9u)];
            float _e174 = l[min(uint((j_3 + 2u)), 9u)];
            float _e183 = l[min(uint((j_3 + 3u)), 9u)];
            float _e191 = l[min(uint((j_3 + 4u)), 9u)];
            c_2 = (_e158 + (exp((-(x_5) * x_5)) * ((((_e163 + (_e167 * n.y)) + ((_e174 * n.y) * n.y)) + (_e183 * abs(n.x))) + ((((_e191 * n.x) * n.x) * n.y) * n.y))));
        }
    }
    float _e206 = c_2;
    return _e206;
}

float3 appleGlass(float2 p_5, float2 pc, float2 half_1, float radius, bool squircle, float sd_1, bool clear_1)
{
    float amount = (float)0;
    float height = (float)0;
    float3 c_3 = (float3)0;
    float3 other = (float3)0;
    float w = 0.716;
    float rim = 0.0;
    uint i_2 = 0u;

    float _e9 = G.scale;
    float s_3 = max(_e9, 0.1);
    float u = (s_3 / 3.0);
    float short_1 = min(half_1.x, half_1.y);
    float side_1 = ((2.0 * short_1) / s_3);
    float d_3 = max(-(sd_1), 0.0);
    float reach = (squircle ? 1.528 : 1.0);
    const float3 _e29 = sdBox(pc, half_1, min((radius * reach), short_1), 2.0);
    float2 n_5 = normalize((_e29.yz + float2(1e-6, 0.0)));
    amount = min((0.5 * side_1), 60.0);
    height = min((0.25 * side_1), 20.0);
    if (clear_1) {
        amount = min((0.65 * side_1), 60.0);
        height = 20.0;
    }
    float _e51 = height;
    float t_3 = clamp((d_3 / (_e51 * s_3)), 0.0, 1.0);
    float _e57 = amount;
    float2 q_5 = (p_5 - (((n_5 * _e57) * s_3) * (1.0 - sqrt(max((1.0 - ((1.0 - t_3) * (1.0 - t_3))), 0.0)))));
    if (clear_1) {
        const float3 _e77 = soft(q_5, (1.0 * u));
        const float _e78 = lumaOf(_e77);
        c_3 = ((0.1262).xxx + (0.9483 * ((_e78).xxx + (0.9665 * (_e77 - (_e78).xxx)))));
    } else {
        float big = (1.0 / (1.0 + exp((-(((side_1 * 3.0) - 349.957)) / 28.708))));
        float sigma_1 = min(((0.728 + (6.043 * big)) + (0.208 * exp(((-(d_3) / u) / 63.119)))), 18.0);
        const float3 _e117 = soft(q_5, (sigma_1 * u));
        float spread = (6.576 * u);
        const float3 _e120 = soft(p_5, spread);
        other = _e120;
        float opacity = clamp(((side_1 - 64.0) / 120.0), 0.0, 0.8);
        if ((opacity > 0.0)) {
            float reachOut = ((0.35 * side_1) * s_3);
            float k_6 = clamp((1.0 - (d_3 / reachOut)), 0.0, 1.0);
            float3 _e140 = other;
            const float3 _e152 = soft((p_5 + ((n_5 * reachOut) * (1.0 - sqrt(max((1.0 - (k_6 * k_6)), 0.0))))), spread);
            other = max(_e140, _e152);
        }
        const float _e154 = lumaOf(_e117);
        float3 _e157 = other;
        const float _e158 = lumaOf(_e157);
        if ((_e158 > _e154)) {
            w = (((0.18 * pow(clamp((1.0 - _e154), 0.0001, 1.0), 3.212)) * opacity) / 0.8);
        }
        float3 _e172 = other;
        float _e173 = w;
        float3 rgb = lerp(_e117, _e172, clamp(_e173, 0.0, 1.0));
        const float _e178 = lumaOf(rgb);
        float3 f_1 = (((0.125 + _e178)).xxx + (1.3 * (rgb - (_e178).xxx)));
        const float _e187 = toneOf(_e178, side_1);
        const float _e191 = lumaOf(f_1);
        c_3 = ((f_1 * (_e187 / 255.0)) / (max(_e191, 0.001)).xxx);
    }
    uint taps = ((u > 0.999) ? 1u : 4u);
    bool loop_init_4 = true;
    [loop] while(true) {
        if (!loop_init_4) {
            uint _e223 = i_2;
            i_2 = (_e223 + 1u);
        }
        loop_init_4 = false;
        uint _e205 = i_2;
        if ((_e205 < taps)) {
        } else {
            break;
        }
        {
            float _e207 = rim;
            uint _e208 = i_2;
            const float _e220 = edgeLight((max(((d_3 + ((float(_e208) + 0.5) / float(taps))) - 0.5), 0.0) / u), n_5, clear_1);
            rim = (_e207 + _e220);
        }
    }
    float3 _e225 = c_3;
    float _e226 = rim;
    return clamp((_e225 + ((_e226 / float(taps))).xxx), (0.0).xxx, (1.0).xxx);
}

float3 appleDockDark(float2 p_6, float sd_2, float2 outward)
{
    float3 c_4 = (float3)0;
    float light[20] = Constructarray20_float_(-0.02285, 0.00452, 0.01396, -0.03821, -0.01243, 0.02689, 0.00257, 0.03553, -0.0233, -0.01851, 0.02758, 0.00402, -0.01219, -0.01644, -0.00777, 0.03613, -0.00201, -0.0398, -0.05041, 0.0008);
    float widths_1[4] = Constructarray4_float_(1.0, 3.0, 9.0, 24.0);
    uint k_3 = 0u;
    float3 far = (0.0).xxx;
    int y_2 = int(-1);
    int x_1 = (int)0;

    float _e5 = G.scale;
    float two = (2.0 / max(_e5, 1.0));
    float depth_1 = (max(-(sd_2), 0.0) * two);
    float2 n_6 = normalize((outward + float2(1e-6, 0.0)));
    float edge = clamp((1.0 - (depth_1 / 27.07)), 0.0, 1.0);
    float f_2 = (1.0 - sqrt(max((1.0 - (edge * edge)), 0.0)));
    float _e43 = G.look[0].w;
    const float3 _e44 = backdrop((p_6 - (n_6 * ((58.537 * f_2) / two))), _e43);
    float luma = dot(_e44, float3(0.2126, 0.7152, 0.0722));
    c_4 = ((((0.72335 * luma) + 0.06952)).xxx + (1.08503 * (_e44 - (luma).xxx)));
    bool loop_init_5 = true;
    [loop] while(true) {
        if (!loop_init_5) {
            uint _e145 = k_3;
            k_3 = (_e145 + 1u);
        }
        loop_init_5 = false;
        uint _e91 = k_3;
        if ((_e91 < 4u)) {
        } else {
            break;
        }
        {
            uint _e94 = k_3;
            uint j_4 = (_e94 * 5u);
            float3 _e97 = c_4;
            uint _e99 = k_3;
            float _e101 = widths_1[min(uint(_e99), 3u)];
            float _e105 = light[min(uint(j_4), 19u)];
            float _e109 = light[min(uint((j_4 + 1u)), 19u)];
            float _e116 = light[min(uint((j_4 + 2u)), 19u)];
            float _e125 = light[min(uint((j_4 + 3u)), 19u)];
            float _e133 = light[min(uint((j_4 + 4u)), 19u)];
            c_4 = (_e97 + ((exp((-(depth_1) / _e101)) * ((((_e105 + (_e109 * n_6.y)) + ((_e116 * n_6.y) * n_6.y)) + (_e125 * abs(n_6.x))) + (((_e133 * n_6.x) * n_6.x) * n_6.y)))).xxx);
        }
    }
    bool loop_init_6 = true;
    [loop] while(true) {
        if (!loop_init_6) {
            int _e177 = y_2;
            y_2 = asint(asuint(_e177) + asuint(int(1)));
        }
        loop_init_6 = false;
        int _e152 = y_2;
        if ((_e152 <= int(1))) {
        } else {
            break;
        }
        {
            x_1 = int(-1);
            bool loop_init_7 = true;
            [loop] while(true) {
                if (!loop_init_7) {
                    int _e174 = x_1;
                    x_1 = asint(asuint(_e174) + asuint(int(1)));
                }
                loop_init_7 = false;
                int _e157 = x_1;
                if ((_e157 <= int(1))) {
                } else {
                    break;
                }
                {
                    float3 _e160 = far;
                    int _e161 = x_1;
                    int _e163 = y_2;
                    const float3 _e171 = backdrop((p_6 + (float2(float(_e161), float(_e163)) * (26.0 / two))), 1.0);
                    far = (_e160 + _e171);
                }
            }
        }
    }
    float3 _e179 = c_4;
    float3 _e200 = far;
    c_4 = (_e179 + ((((exp((-(depth_1) / 6.0)) * 0.13513) + (exp((-(depth_1) / 18.0)) * -0.042)) + (exp((-(depth_1) / 50.0)) * 0.00104)) * ((_e200 / (9.0).xxx) - _e44)));
    float3 _e207 = c_4;
    c_4 = (_e207 + ((-0.01223 * max((luma - 0.29412), 0.0))).xxx);
    float3 _e216 = c_4;
    c_4 = (_e216 + ((-0.06238 * max((luma - 0.41176), 0.0))).xxx);
    float3 _e225 = c_4;
    c_4 = (_e225 + ((-0.0873 * max((luma - 0.54902), 0.0))).xxx);
    float3 _e234 = c_4;
    c_4 = (_e234 + ((-0.03494 * max((luma - 0.68627), 0.0))).xxx);
    float e0_ = exp((-(((depth_1 - 0.4) / 0.9)) * ((depth_1 - 0.4) / 0.9)));
    float3 _e254 = c_4;
    c_4 = (_e254 + ((e0_ * ((((0.06896 + (0.01756 * n_6.y)) + ((0.03974 * n_6.y) * n_6.y)) + (0.0467 * abs(n_6.x))) + ((((-0.00819 * n_6.x) * n_6.x) * n_6.y) * n_6.y)))).xxx);
    float e1_ = exp((-(((depth_1 - 2.2) / 1.3)) * ((depth_1 - 2.2) / 1.3)));
    float3 _e295 = c_4;
    c_4 = (_e295 + ((e1_ * ((((0.00714 + (-0.00057 * n_6.y)) + ((-0.00497 * n_6.y) * n_6.y)) + (-0.00375 * abs(n_6.x))) + ((((-0.00548 * n_6.x) * n_6.x) * n_6.y) * n_6.y)))).xxx);
    float3 _e325 = c_4;
    return clamp(_e325, (0.0).xxx, (1.0).xxx);
}

float3 appleDockLight(float2 p_7, float sd_3, float2 outward_1)
{
    float3 c_5 = (float3)0;
    float light_1[20] = Constructarray20_float_(0.02798, 0.00159, 0.03595, -0.03747, -0.00175, 0.05916, -0.0005, 0.04375, -0.04804, -0.01144, 0.02469, 0.00257, -0.0025, -0.03542, -0.01087, 0.00981, -0.00136, -0.0148, -0.00864, 0.00851);
    float widths_2[4] = Constructarray4_float_(1.0, 3.0, 9.0, 24.0);
    uint k_4 = 0u;
    float3 far_1 = (0.0).xxx;
    int y_3 = int(-1);
    int x_2 = (int)0;

    float _e5 = G.scale;
    float two_1 = (2.0 / max(_e5, 1.0));
    float depth_2 = (max(-(sd_3), 0.0) * two_1);
    float2 n_7 = normalize((outward_1 + float2(1e-6, 0.0)));
    float edge_1 = clamp((1.0 - (depth_2 / 26.802)), 0.0, 1.0);
    float f_3 = (1.0 - sqrt(max((1.0 - (edge_1 * edge_1)), 0.0)));
    float _e43 = G.look[0].w;
    const float3 _e44 = backdrop((p_7 - (n_7 * ((58.377 * f_3) / two_1))), _e43);
    float luma_1 = dot(_e44, float3(0.2126, 0.7152, 0.0722));
    c_5 = ((((0.74747 * luma_1) + 0.14912)).xxx + (1.242 * (_e44 - (luma_1).xxx)));
    bool loop_init_8 = true;
    [loop] while(true) {
        if (!loop_init_8) {
            uint _e145 = k_4;
            k_4 = (_e145 + 1u);
        }
        loop_init_8 = false;
        uint _e91 = k_4;
        if ((_e91 < 4u)) {
        } else {
            break;
        }
        {
            uint _e94 = k_4;
            uint j_5 = (_e94 * 5u);
            float3 _e97 = c_5;
            uint _e99 = k_4;
            float _e101 = widths_2[min(uint(_e99), 3u)];
            float _e105 = light_1[min(uint(j_5), 19u)];
            float _e109 = light_1[min(uint((j_5 + 1u)), 19u)];
            float _e116 = light_1[min(uint((j_5 + 2u)), 19u)];
            float _e125 = light_1[min(uint((j_5 + 3u)), 19u)];
            float _e133 = light_1[min(uint((j_5 + 4u)), 19u)];
            c_5 = (_e97 + ((exp((-(depth_2) / _e101)) * ((((_e105 + (_e109 * n_7.y)) + ((_e116 * n_7.y) * n_7.y)) + (_e125 * abs(n_7.x))) + (((_e133 * n_7.x) * n_7.x) * n_7.y)))).xxx);
        }
    }
    bool loop_init_9 = true;
    [loop] while(true) {
        if (!loop_init_9) {
            int _e177 = y_3;
            y_3 = asint(asuint(_e177) + asuint(int(1)));
        }
        loop_init_9 = false;
        int _e152 = y_3;
        if ((_e152 <= int(1))) {
        } else {
            break;
        }
        {
            x_2 = int(-1);
            bool loop_init_10 = true;
            [loop] while(true) {
                if (!loop_init_10) {
                    int _e174 = x_2;
                    x_2 = asint(asuint(_e174) + asuint(int(1)));
                }
                loop_init_10 = false;
                int _e157 = x_2;
                if ((_e157 <= int(1))) {
                } else {
                    break;
                }
                {
                    float3 _e160 = far_1;
                    int _e161 = x_2;
                    int _e163 = y_3;
                    const float3 _e171 = backdrop((p_7 + (float2(float(_e161), float(_e163)) * (26.0 / two_1))), 1.0);
                    far_1 = (_e160 + _e171);
                }
            }
        }
    }
    float3 _e179 = c_5;
    float3 _e200 = far_1;
    c_5 = (_e179 + ((((exp((-(depth_2) / 6.0)) * 0.02286) + (exp((-(depth_2) / 18.0)) * 0.00707)) + (exp((-(depth_2) / 50.0)) * -0.00449)) * ((_e200 / (9.0).xxx) - _e44)));
    float3 _e207 = c_5;
    c_5 = (_e207 + ((0.01125 * max((luma_1 - 0.29412), 0.0))).xxx);
    float3 _e216 = c_5;
    c_5 = (_e216 + ((0.01108 * max((luma_1 - 0.41176), 0.0))).xxx);
    float3 _e225 = c_5;
    c_5 = (_e225 + ((-0.05674 * max((luma_1 - 0.54902), 0.0))).xxx);
    float3 _e234 = c_5;
    c_5 = (_e234 + ((0.05714 * max((luma_1 - 0.68627), 0.0))).xxx);
    float e0_1 = exp((-(((depth_2 - 0.4) / 0.9)) * ((depth_2 - 0.4) / 0.9)));
    float3 _e254 = c_5;
    c_5 = (_e254 + ((e0_1 * ((((0.12636 + (-0.00031 * n_7.y)) + ((0.10543 * n_7.y) * n_7.y)) + (-0.06006 * abs(n_7.x))) + ((((-0.06483 * n_7.x) * n_7.x) * n_7.y) * n_7.y)))).xxx);
    float e1_1 = exp((-(((depth_2 - 2.2) / 1.3)) * ((depth_2 - 2.2) / 1.3)));
    float3 _e295 = c_5;
    c_5 = (_e295 + ((e1_1 * ((((0.02342 + (-0.00062 * n_7.y)) + ((-0.03167 * n_7.y) * n_7.y)) + (-0.02117 * abs(n_7.x))) + ((((-0.03834 * n_7.x) * n_7.x) * n_7.y) * n_7.y)))).xxx);
    float3 _e325 = c_5;
    return clamp(_e325, (0.0).xxx, (1.0).xxx);
}

float3 glass(float2 p_8, float3 under, uint i_3)
{
    float radius_1 = (float)0;
    bool local_3 = (bool)0;
    float3 out_ = (float3)0;
    bool local_4 = (bool)0;
    bool local_5 = (bool)0;
    float3 c_6 = (float3)0;

    float _e8 = G.slabs[i_3].style.x;
    bool tile = (_e8 == 1.0);
    float4 s_4 = G.slabs[i_3].rect;
    float2 half_4 = (s_4.zw * 0.5);
    float2 pc_2 = (p_8 - (s_4.xy + half_4));
    float short_2 = min(half_4.x, half_4.y);
    float2 apart = (abs(pc_2) - half_4);
    if ((max(apart.x, apart.y) > (short_2 * 0.35))) {
        return under;
    }
    float _e37 = G.look[4].z;
    float _e42 = G.look[4].w;
    radius_1 = (short_2 * (tile ? _e42 : _e37));
    if (tile) {
        float _e53 = G.slabs[i_3].color.z;
        local_3 = (_e53 > 0.0);
    } else {
        local_3 = false;
    }
    bool _e57 = local_3;
    if (_e57) {
        float _e58 = radius_1;
        float _e64 = G.slabs[i_3].color.z;
        radius_1 = min(_e58, _e64);
    }
    float _e66 = radius_1;
    float _e71 = G.look[4].y;
    const float3 _e72 = sdBox(pc_2, half_4, _e66, _e71);
    float _e77 = G.look[4].x;
    out_ = (under * (1.0 - ((_e77 * (tile ? 0.75 : 1.0)) * (1.0 - smoothstep(0.0, (short_2 * 0.35), max(_e72.x, 0.0))))));
    float cover = (1.0 - smoothstep(-0.7, 0.7, _e72.x));
    if ((cover <= 0.0)) {
        float3 _e104 = out_;
        return _e104;
    }
    float _e107 = G.apple;
    if ((_e107 > 0.5)) {
        local_4 = (i_3 == 0u);
    } else {
        local_4 = false;
    }
    bool _e115 = local_4;
    if (_e115) {
        local_5 = !(tile);
    } else {
        local_5 = false;
    }
    bool _e120 = local_5;
    if (_e120) {
        float _e123 = G.apple;
        if ((_e123 > 2.5)) {
            float3 _e126 = out_;
            float _e127 = radius_1;
            float _e132 = G.look[4].y;
            float _e138 = G.apple;
            const float3 _e141 = appleGlass(p_8, pc_2, half_4, _e127, (_e132 > 2.05), _e72.x, (_e138 < 3.5));
            return lerp(_e126, _e141, cover);
        }
        float _e145 = G.apple;
        if ((_e145 > 1.5)) {
            float3 _e148 = out_;
            const float3 _e151 = appleDockLight(p_8, _e72.x, _e72.yz);
            return lerp(_e148, _e151, cover);
        }
        float3 _e153 = out_;
        const float3 _e156 = appleDockDark(p_8, _e72.x, _e72.yz);
        return lerp(_e153, _e156, cover);
    }
    float _e160 = G.scale;
    float bevel = min(short_2, (35.2 * max(_e160, 1.0)));
    float prox = (1.0 - clamp((-(_e72.x) / bevel), 0.0, 1.0));
    if ((prox <= 0.0)) {
        float _e181 = G.look[0].w;
        float _e186 = G.look[1].w;
        const float3 _e190 = backdrop(p_8, (_e181 * (tile ? _e186 : 1.0)));
        c_6 = _e190;
    } else {
        float _e196 = G.look[4].y;
        const float3 _e197 = sdBox(pc_2, half_4, short_2, _e196);
        float2 n_8 = normalize((lerp(_e72.yz, _e197.yz, smoothstep(0.0, (0.35 * short_2), -(_e72.x))) + float2(1e-6, 0.0)));
        float _e215 = G.look[0].x;
        float _e220 = G.look[1].z;
        float refr = (_e215 * (tile ? _e220 : 1.0));
        float _e229 = G.look[0].y;
        float2 off = (((-(n_8) * pow(prox, _e229)) * refr) * bevel);
        float _e238 = G.look[0].z;
        float disp = ((0.28 * _e238) * pow(prox, 1.8));
        float _e248 = G.look[0].w;
        float _e253 = G.look[1].w;
        float _e261 = G.look[1].x;
        float _e266 = G.look[1].y;
        float frostMix_1 = lerp((_e248 * (tile ? _e253 : 1.0)), _e261, pow(prox, _e266));
        const float3 _e273 = backdrop((p_8 + (off * (1.0 + disp))), frostMix_1);
        const float3 _e276 = backdrop((p_8 + off), frostMix_1);
        const float3 _e282 = backdrop((p_8 + (off * (1.0 - disp))), frostMix_1);
        c_6 = float3(_e273.x, _e276.y, _e282.z);
    }
    if ((i_3 == 0u)) {
        float3 _e287 = c_6;
        float _e292 = G.look[2].w;
        float _e302 = G.look[3].x;
        c_6 = lerp((_e287 * _e292), float3(0.125, 0.125, 0.13), _e302);
    }
    float _e309 = G.slabs[i_3].style.y;
    if ((_e309 > 0.5)) {
        float3 _e312 = c_6;
        float _e321 = G.look[3].y;
        c_6 = lerp(_e312, float3(0.064, 0.064, 0.068), _e321);
    }
    float3 _e323 = c_6;
    float luma_2 = dot(_e323, float3(0.2126, 0.7152, 0.0722));
    float3 _e330 = c_6;
    float _e335 = G.look[2].x;
    c_6 = max(lerp((luma_2).xxx, _e330, _e335), (0.0).xxx);
    float3 _e340 = c_6;
    float _e347 = G.look[2].y;
    float _e352 = G.look[2].z;
    float _e356 = G.hover;
    c_6 = lerp(_e340, (1.0).xxx, ((float(i_3) == _e356) ? _e352 : _e347));
    float lit_ = abs(dot(_e72.yz, float2(-0.4472136, -0.8944272)));
    float edge_2 = (1.0 - smoothstep(0.3, 1.9, -(_e72.x)));
    float3 _e373 = c_6;
    float _e387 = G.look[3].z;
    c_6 = lerp(_e373, (1.0).xxx, min(((edge_2 * (0.08 + (0.3 * pow(lit_, 3.0)))) * _e387), 1.0));
    float3 _e392 = c_6;
    float _e407 = G.look[3].w;
    c_6 = (_e392 + ((((1.0 - smoothstep(0.0, 7.0, -(_e72.x))) * pow(lit_, 4.0)) * _e407)).xxx);
    float3 _e411 = out_;
    float3 _e412 = c_6;
    return lerp(_e411, _e412, cover);
}

float3 pill(float2 p_9, float4 rect)
{
    float2 half_5 = (rect.zw * 0.5);
    const float3 _e12 = sdBox((p_9 - (rect.xy + half_5)), half_5, min(half_5.x, half_5.y), 2.0);
    return _e12;
}

float coverage(float d)
{
    return (1.0 - smoothstep(-0.7, 0.7, d));
}

float3 sdStadium(float2 pw, float2 half_2)
{
    float2 g_1 = (float2)0;
    bool local_6 = (bool)0;

    float r_1 = min(half_2.x, half_2.y);
    float2 q_6 = ((abs(pw) - half_2) + (r_1).xx);
    float sd_6 = ((min(max(q_6.x, q_6.y), 0.0) + length(max(q_6, (0.0).xx))) - r_1);
    if ((q_6.x > 0.0)) {
        local_6 = (q_6.y > 0.0);
    } else {
        local_6 = false;
    }
    bool _e30 = local_6;
    if (_e30) {
        g_1 = normalize(q_6);
    } else {
        if ((q_6.x > q_6.y)) {
            g_1 = float2(1.0, 0.0);
        } else {
            g_1 = float2(0.0, 1.0);
        }
    }
    float2 _e41 = g_1;
    return float3(sd_6, (_e41 * ((pw >= (0.0).xx) ? (1.0).xx : (-1.0).xx)));
}

bool covered_by_shape(float2 p_10, uint i_4)
{
    uint j = 0u;
    bool local_7 = (bool)0;
    bool local_8 = (bool)0;
    bool local_9 = (bool)0;

    bool loop_init_11 = true;
    [loop] while(true) {
        if (!loop_init_11) {
            uint _e45 = j;
            j = (_e45 + 1u);
        }
        loop_init_11 = false;
        uint _e4 = j;
        if ((_e4 < i_4)) {
        } else {
            break;
        }
        {
            uint _e8 = j;
            Slab t_4 = G.slabs[_e8];
            if (!((t_4.style.x < 2.0))) {
                local_7 = (t_4.style.x == 2.0);
            } else {
                local_7 = true;
            }
            bool _e23 = local_7;
            if (_e23) {
                local_8 = all((p_10 >= t_4.rect.xy));
            } else {
                local_8 = false;
            }
            bool _e31 = local_8;
            if (_e31) {
                local_9 = all((p_10 <= (t_4.rect.xy + t_4.rect.zw)));
            } else {
                local_9 = false;
            }
            bool _e42 = local_9;
            if (_e42) {
                return true;
            }
        }
    }
    return false;
}

typedef float ret_Constructarray5_float_[5];
ret_Constructarray5_float_ Constructarray5_float_(float arg0, float arg1, float arg2, float arg3, float arg4) {
    float ret[5] = { arg0, arg1, arg2, arg3, arg4 };
    return ret;
}

float3 blurred(float2 p_11)
{
    float3 sum_1 = (0.0).xxx;
    float total = 0.0;
    int y_4 = int(-4);
    int x_3 = (int)0;
    float k_5[5] = Constructarray5_float_(1.0, 4.0, 6.0, 4.0, 1.0);
    float3 c_7 = (0.0).xxx;
    int y_5 = int(0);
    int x_4 = (int)0;

    float _e2 = blur_radius;
    float _e5 = G.scale;
    float r_2 = (_e2 * max(_e5, 1.0));
    float _e10 = blur_radius;
    if ((_e10 > 1.0)) {
        float sigma_2 = (0.6 * r_2);
        bool loop_init_12 = true;
        [loop] while(true) {
            if (!loop_init_12) {
                int _e58 = y_4;
                y_4 = asint(asuint(_e58) + asuint(int(1)));
            }
            loop_init_12 = false;
            int _e22 = y_4;
            if ((_e22 <= int(4))) {
            } else {
                break;
            }
            {
                x_3 = int(-4);
                bool loop_init_13 = true;
                [loop] while(true) {
                    if (!loop_init_13) {
                        int _e55 = x_3;
                        x_3 = asint(asuint(_e55) + asuint(int(1)));
                    }
                    loop_init_13 = false;
                    int _e27 = x_3;
                    if ((_e27 <= int(4))) {
                    } else {
                        break;
                    }
                    {
                        int _e30 = x_3;
                        int _e32 = y_4;
                        float2 o_1 = (float2(float(_e30), float(_e32)) * 0.6);
                        float w_2 = exp((-0.5 * dot(o_1, o_1)));
                        float3 _e41 = sum_1;
                        const float2 _e46 = wallUV((p_11 + (o_1 * sigma_2)));
                        float4 _e48 = wall.SampleLevel(samp, _e46, 0.0);
                        sum_1 = (_e41 + (w_2 * _e48.xyz));
                        float _e52 = total;
                        total = (_e52 + w_2);
                    }
                }
            }
        }
        float3 _e60 = sum_1;
        float _e61 = total;
        return (_e60 / (_e61).xxx);
    }
    bool loop_init_14 = true;
    [loop] while(true) {
        if (!loop_init_14) {
            int _e117 = y_5;
            y_5 = asint(asuint(_e117) + asuint(int(1)));
        }
        loop_init_14 = false;
        int _e76 = y_5;
        if ((_e76 < int(5))) {
        } else {
            break;
        }
        {
            x_4 = int(0);
            bool loop_init_15 = true;
            [loop] while(true) {
                if (!loop_init_15) {
                    int _e114 = x_4;
                    x_4 = asint(asuint(_e114) + asuint(int(1)));
                }
                loop_init_15 = false;
                int _e81 = x_4;
                if ((_e81 < int(5))) {
                } else {
                    break;
                }
                {
                    int _e84 = x_4;
                    int _e88 = y_5;
                    float2 at_2 = (p_11 + ((float2(float(asint(asuint(_e84) - asuint(int(2)))), float(asint(asuint(_e88) - asuint(int(2))))) * 0.6) * r_2));
                    float3 _e97 = c_7;
                    int _e98 = x_4;
                    float _e100 = k_5[min(uint(_e98), 4u)];
                    int _e101 = y_5;
                    float _e103 = k_5[min(uint(_e101), 4u)];
                    const float2 _e107 = wallUV(at_2);
                    float4 _e109 = wall.SampleLevel(samp, _e107, 0.0);
                    c_7 = (_e97 + ((_e100 * _e103) * _e109.xyz));
                }
            }
        }
    }
    float3 _e119 = c_7;
    return (_e119 / (256.0).xxx);
}

typedef float ret_Constructarray9_float_[9];
ret_Constructarray9_float_ Constructarray9_float_(float arg0, float arg1, float arg2, float arg3, float arg4, float arg5, float arg6, float arg7, float arg8) {
    float ret[9] = { arg0, arg1, arg2, arg3, arg4, arg5, arg6, arg7, arg8 };
    return ret;
}

float bar_bend(float depth)
{
    float d_1[9] = Constructarray9_float_(0.0, 0.333, 1.667, 3.333, 5.333, 7.667, 10.333, 13.667, 15.5);
    float m[9] = Constructarray9_float_(5.0, 8.6, 15.93, 13.27, 7.37, 3.17, 1.3, 0.2, 0.0);
    int i_5 = int(0);
    bool local_10 = (bool)0;

    float q_7 = clamp(depth, 0.0, 15.5);
    [loop] while(true) {
        int _e28 = i_5;
        if ((_e28 < int(7))) {
            int _e33 = i_5;
            float _e37 = d_1[min(uint(asint(asuint(_e33) + asuint(int(1)))), 8u)];
            local_10 = (q_7 >= _e37);
        } else {
            local_10 = false;
        }
        bool _e40 = local_10;
        if (_e40) {
        } else {
            break;
        }
        {
            int _e42 = i_5;
            i_5 = asint(asuint(_e42) + asuint(int(1)));
        }
    }
    int _e44 = i_5;
    float _e46 = m[min(uint(_e44), 8u)];
    int _e47 = i_5;
    float _e51 = m[min(uint(asint(asuint(_e47) + asuint(int(1)))), 8u)];
    int _e52 = i_5;
    float _e54 = d_1[min(uint(_e52), 8u)];
    int _e56 = i_5;
    float _e60 = d_1[min(uint(asint(asuint(_e56) + asuint(int(1)))), 8u)];
    int _e61 = i_5;
    float _e63 = d_1[min(uint(_e61), 8u)];
    return lerp(_e46, _e51, ((q_7 - _e54) / (_e60 - _e63)));
}

float3 toned(float3 c_8, float boost)
{
    float y_6 = dot(c_8, float3(0.2126, 0.7152, 0.0722));
    float3 k_7 = clamp(lerp((y_6).xxx, c_8, 1.3), (0.0).xxx, (1.0).xxx);
    float3 low = lerp((0.125).xxx, (0.525).xxx, (k_7 * 2.0));
    float3 high = lerp((0.525).xxx, (0.725).xxx, ((k_7 * 2.0) - (1.0).xxx));
    return (((k_7 < (0.5).xxx) ? low : high) + (boost).xxx);
}

float3 barFrost(float2 p_12, float3 under_1, Slab s, uint i_6, float sd_4, float2 n_1)
{
    float3 behind = (float3)0;
    float3 near = (float3)0;

    float _e8 = G.scale;
    float sc = max(_e8, 1.0);
    behind = under_1;
    near = under_1;
    const bool _e13 = covered_by_shape(p_12, i_6);
    if (!(_e13)) {
        const float _e16 = bar_bend(-(sd_4));
        const float3 _e20 = blurred((p_12 - ((n_1 * _e16) * sc)));
        behind = _e20;
        const float3 _e21 = blurred(p_12);
        near = _e21;
    }
    float3 _e22 = behind;
    const float3 _e27 = toned(_e22, (s.color.x - 0.11372549));
    float amb = (BAR_AMB * exp((-(max(-(sd_4), 0.0)) / BAR_AMB_W)));
    float3 _e37 = near;
    return clamp(lerp(_e27, (_e37 * BAR_AMB_GAIN), amb), (0.0).xxx, (1.0).xxx);
}

float3 pillColorOps(float3 cIn, float sd_5, float2 n_2, float short_, float sat, float lift, float bw, float bb, float spec, float angle)
{
    float3 c_9 = (float3)0;

    float l_1 = dot(cIn, float3(0.2126, 0.7152, 0.0722));
    c_9 = (max(lerp((l_1).xxx, cIn, sat), (0.0).xxx) + (lift).xxx);
    float depth_3 = -(sd_5);
    float3 _e24 = c_9;
    float _e27 = G.scale;
    float _e35 = G.scale;
    c_9 = (_e24 + (((1.0 - smoothstep((bw - (0.7 / max(_e27, 1.0))), (bw + (0.7 / max(_e35, 1.0))), depth_3)) * bb)).xxx);
    float ang = radians(angle);
    float ndl = dot(n_2, float2(cos(ang), sin(ang)));
    float lobe = (pow(max(ndl, 0.0), 8.0) + (0.35 * pow(max(-(ndl), 0.0), 8.0)));
    float sw = (max((max(bw, 1.0) * 2.0), (0.12 * short_)) + AA_PX);
    float3 _e73 = c_9;
    c_9 = (_e73 + (((spec * lobe) * (1.0 - smoothstep(0.0, sw, depth_3)))).xxx);
    float3 _e82 = c_9;
    return _e82;
}

float3 barBody(float2 p_13, float3 under_2, Slab s_1, uint i_7)
{
    float3 body = (float3)0;

    float _e6 = G.scale;
    float sc_1 = max(_e6, 1.0);
    float2 half_6 = ((s_1.rect.zw * 0.5) / (sc_1).xx);
    const float3 _e21 = sdStadium((((p_13 - s_1.rect.xy) / (sc_1).xx) - half_6), half_6);
    float cover_1 = (1.0 - smoothstep(-0.7, 0.7, (_e21.x * sc_1)));
    if ((cover_1 <= 0.0)) {
        return under_2;
    }
    float short_3 = min(half_6.x, half_6.y);
    body = s_1.color.xyz;
    if ((s_1.style.y > 0.5)) {
        const float3 _e44 = barFrost(p_13, under_2, s_1, i_7, _e21.x, _e21.yz);
        body = _e44;
    }
    float3 _e45 = body;
    float _e52 = through_lens;
    float _e58 = through_lens;
    const float3 _e63 = pillColorOps(_e45, _e21.x, _e21.yz, short_3, 1.0, 0.0, 0.90000004, (BAR_RIM * (1.0 - _e52)), (BAR_SPEC * (1.0 - _e58)), -60.0);
    return lerp(under_2, _e63, (cover_1 * s_1.color.w));
}

float3 scene(float2 p_14, uint n_3)
{
    float3 c_10 = (float3)0;
    uint i_8 = 0u;
    float d_2 = (float)0;

    const float2 _e4 = wallUV(p_14);
    float4 _e6 = wall.SampleLevel(samp, _e4, 0.0);
    c_10 = _e6.xyz;
    bool loop_init_16 = true;
    [loop] while(true) {
        if (!loop_init_16) {
            uint _e81 = i_8;
            i_8 = (_e81 + 1u);
        }
        loop_init_16 = false;
        uint _e11 = i_8;
        if ((_e11 < n_3)) {
        } else {
            break;
        }
        {
            uint _e15 = i_8;
            float kind = G.slabs[_e15].style.x;
            if ((kind < 2.0)) {
                float3 _e22 = c_10;
                uint _e23 = i_8;
                const float3 _e24 = glass(p_14, _e22, _e23);
                c_10 = _e24;
            } else {
                if ((kind == 4.0)) {
                    float3 _e27 = c_10;
                    uint _e30 = i_8;
                    Slab _e32 = G.slabs[_e30];
                    uint _e33 = i_8;
                    const float3 _e34 = barBody(p_14, _e27, _e32, _e33);
                    c_10 = _e34;
                } else {
                    if ((kind == 2.0)) {
                        uint _e39 = i_8;
                        float4 col = G.slabs[_e39].color;
                        uint _e45 = i_8;
                        float4 rect_1 = G.slabs[_e45].rect;
                        uint _e51 = i_8;
                        float r_3 = G.slabs[_e51].style.y;
                        const float3 _e56 = pill(p_14, rect_1);
                        d_2 = _e56.x;
                        if ((r_3 > 0.0)) {
                            const float3 _e71 = sdBox(((p_14 - rect_1.xy) - (rect_1.zw * 0.5)), (rect_1.zw * 0.5), r_3, 2.6);
                            d_2 = _e71.x;
                        }
                        float3 _e73 = c_10;
                        float _e76 = d_2;
                        const float _e77 = coverage(_e76);
                        c_10 = lerp(_e73, col.xyz, (col.w * _e77));
                    }
                }
            }
        }
    }
    float3 _e83 = c_10;
    return _e83;
}

float4 label(float2 p_15)
{
    float2 q_1 = (float2)0;
    bool under_3 = false;
    bool vacated = false;
    uint i_9 = 0u;
    bool local_11 = (bool)0;
    bool local_12 = (bool)0;
    bool local_13 = (bool)0;

    q_1 = p_15;
    bool loop_init_17 = true;
    [loop] while(true) {
        if (!loop_init_17) {
            uint _e101 = i_9;
            i_9 = (_e101 + 1u);
        }
        loop_init_17 = false;
        uint _e8 = i_9;
        float _e11 = G.count;
        if ((_e8 < min(naga_f2u32(_e11), 96u))) {
        } else {
            break;
        }
        {
            uint _e18 = i_9;
            Slab s_5 = G.slabs[_e18];
            if ((s_5.style.x == 4.0)) {
                local_11 = (s_5.style.z > 0.0);
            } else {
                local_11 = false;
            }
            bool _e32 = local_11;
            if (_e32) {
                float2 rel = (p_15 - (s_5.rect.xy + (s_5.rect.zw * 0.5)));
                if (all((abs(rel) <= (s_5.rect.zw * 0.5)))) {
                    q_1 = ((p_15 - rel) + (rel * s_5.style.z));
                }
            }
            if ((s_5.style.x == 1.0)) {
                float2 rel_1 = (p_15 - (s_5.rect.xy + (s_5.rect.zw * 0.5)));
                if (all((abs(rel_1) <= (s_5.rect.zw * 0.5)))) {
                    q_1 = (((p_15 - rel_1) + (rel_1 * s_5.style.z)) - s_5.color.xy);
                    under_3 = true;
                } else {
                    if ((s_5.color.x != 0.0)) {
                        local_12 = all((abs((rel_1 + s_5.color.xy)) <= (s_5.rect.zw * 0.5)));
                    } else {
                        local_12 = false;
                    }
                    bool _e98 = local_12;
                    if (_e98) {
                        vacated = true;
                    }
                }
            }
        }
    }
    bool _e103 = vacated;
    if (_e103) {
        bool _e106 = under_3;
        local_13 = !(_e106);
    } else {
        local_13 = false;
    }
    bool _e109 = local_13;
    if (_e109) {
        return (0.0).xxxx;
    }
    float2 _e114 = q_1;
    float2 _e117 = G.size;
    float4 _e120 = labels.SampleLevel(samp, (_e114 / _e117), 0.0);
    return _e120;
}

float3 labelled(float2 p_16, float3 c_11)
{
    const float4 _e2 = label(p_16);
    return lerp(c_11, _e2.xyz, _e2.w);
}

float4 selected(float4 t_1)
{
    float3 _e3 = ink_tint;
    return float4((t_1.xyz * _e3), min((t_1.w / LABEL_DIM), 1.0));
}

float3 pillGeo(float2 pc_1, float2 half_3, float morph)
{
    float amt = clamp(abs(morph), 0.0, 4.0);
    if ((amt <= 0.0001)) {
        const float3 _e9 = sdStadium(pc_1, half_3);
        return _e9;
    }
    float2 d_4 = float2(float(sign(morph)), 0.0);
    float a_1 = max((1.0 + amt), 0.2);
    float pu = dot(pc_1, d_4);
    float bulge = (1.0 + (0.25 * clamp(amt, 0.0, 1.0)));
    float au = ((pu > 0.0) ? (a_1 * bulge) : a_1);
    float ap = (1.0 / a_1);
    float2 pw_1 = (((pu / au) * d_4) + ((pc_1 - (pu * d_4)) / (ap).xx));
    const float3 _e38 = sdStadium(pw_1, half_3);
    float nu = dot(_e38.yz, d_4);
    float2 gw = (((nu / au) * d_4) + ((_e38.yz - (nu * d_4)) / (ap).xx));
    float gl = max(length(gw), 0.0001);
    return float3((_e38.x / gl), (gw / (gl).xx));
}

float4 pillContent(float2 q_2, float4 bar, float2 z)
{
    float _e5 = G.scale;
    float sc_2 = max(_e5, 1.0);
    float2 half_7 = ((bar.zw * 0.5) / (sc_2).xx);
    const float3 _e18 = sdStadium((((q_2 - bar.xy) / (sc_2).xx) - half_7), half_7);
    float sb = _e18.x;
    float rim_1 = (CONTENT_RIM * clamp((((0.5 * sc_2) + 0.5) - (abs((sb + (0.5 * 0.5))) * sc_2)), 0.0, 1.0));
    const float4 _e36 = label((q_2 + z));
    const float4 _e37 = selected(_e36);
    float4 lab = float4((_e37.xyz * _e37.w), _e37.w);
    return (lab + ((float4((0.988).xxx, 1.0) * rim_1) * (1.0 - lab.w)));
}

float4 pillContentAA(float2 q_3, float4 bar_1, float2 st, bool aa, float2 z_1)
{
    if (!(aa)) {
        const float4 _e6 = pillContent(q_3, bar_1, z_1);
        return _e6;
    }
    const float4 _e8 = pillContent((q_3 - st), bar_1, z_1);
    const float4 _e9 = pillContent(q_3, bar_1, z_1);
    const float4 _e14 = pillContent((q_3 + st), bar_1, z_1);
    return (((_e8 + (_e9 * 2.0)) + _e14) * 0.25);
}

PillOut ConstructPillOut(float3 arg0, float3 arg1, float arg2) {
    PillOut ret = (PillOut)0;
    ret.under = arg0;
    ret.c = arg1;
    ret.cover = arg2;
    return ret;
}

PillOut pillLens(float2 p_17, Slab s_2, uint n_4, float3 cIn_1)
{
    float2 e = (float2)0;
    bool local_14 = (bool)0;
    float3 c_12 = (float3)0;
    bool local_15 = (bool)0;
    float2 split = (0.0).xx;
    int t_2 = int(0);
    bool local_16 = (bool)0;
    float ax = 0.0;
    float sx = (float)0;
    float4 tG = (float4)0;
    float4 tR = (float4)0;
    float4 tB = (float4)0;
    float3 res = (float3)0;

    float _e6 = G.scale;
    float sc_3 = max(_e6, 1.0);
    bool isPill = (s_2.style.y > 0.5);
    float2 ctr = (s_2.rect.xy + (0.5 * s_2.rect.zw));
    float2 pc_3 = ((p_17 - ctr) / (sc_3).xx);
    float2 half_8 = ((s_2.rect.zw * 0.5) / (sc_3).xx);
    float short_4 = min(half_8.x, half_8.y);
    const float3 _e34 = pillGeo(pc_3, half_8, s_2.style.z);
    float sd_7 = _e34.x;
    float2 nr = normalize(lerp(_e34.yz, normalize(((pc_3 / (half_8 * half_8)) + float2(1e-6, 0.0))), (isPill ? PILL_OVAL : LENS_OVAL)));
    float k_8 = clamp(s_2.style.w, 0.0, 1.0);
    float refract_ = lerp(0.9, 1.4, k_8);
    float disp_1 = lerp(0.3, 0.36, k_8);
    float lift_1 = lerp(0.16, (isPill ? -0.089 : 0.0), k_8);
    float sat_1 = lerp(1.3, (isPill ? 1.463 : 1.1), k_8);
    float border = lerp(0.45, (isPill ? 0.289 : 0.6), k_8);
    float spec_1 = lerp(0.55, (isPill ? 0.533 : 0.35), k_8);
    float angle_1 = lerp(-45.0, (isPill ? -90.5 : -90.0), k_8);
    float shDark = lerp(0.0, (isPill ? 0.036 : 0.18), k_8);
    float shSpread = lerp(0.45, (isPill ? 1.0 : 0.3), k_8);
    float shThick = lerp(3.5, (isPill ? 0.5 : 3.0), k_8);
    float dn = (max(sd_7, 0.0) / short_4);
    float sh = (pow((1.0 - smoothstep(0.0, max(shSpread, 0.0001), dn)), clamp(shThick, 0.1, 20.0)) * shDark);
    float3 under_4 = (cIn_1 * (1.0 - sh));
    float cover_2 = (1.0 - smoothstep(-0.7, 0.7, (sd_7 * sc_3)));
    if ((cover_2 <= 0.001)) {
        const PillOut pillout = ConstructPillOut(under_4, under_4, 0.0);
        return pillout;
    }
    float prox_1 = (1.0 - clamp((-(sd_7) / short_4), 0.0, 1.0));
    float2 off_1 = (((-(nr) * pow(prox_1, 5.0)) * refract_) * short_4);
    float bw_1 = max(min((isPill ? PILL_BAND : LENS_BAND), short_4), 1.0);
    float tr = (1.0 - clamp((-(sd_7) / bw_1), 0.0, 1.0));
    float A = ((isPill ? PILL_BEND : LENS_BEND) * k_8);
    float fall = (isPill ? PILL_FALL : LENS_FALL);
    float trn = pow(tr, fall);
    float dtr = (fall * pow(tr, (fall - 1.0)));
    float S = ((-(A) * bw_1) * trn);
    e = (isPill ? float2(2.543, 4.637) : float2(5.158, 5.603));
    if (!(isPill)) {
        local_14 = (s_2.color.z == 2.0);
    } else {
        local_14 = false;
    }
    bool _e184 = local_14;
    if (_e184) {
        e = float2(0.184, 0.0);
    }
    float2 _e188 = e;
    float2 shr = ((1.0).xx + ((_e188 / half_8) * k_8));
    float2 base = (pc_3 * shr);
    float kA = min(1.0, (k_8 * 10.0));
    float2 lp = (base - (((nr * A) * bw_1) * trn));
    float2 q_8 = (ctr + (lerp((pc_3 + off_1), lp, kA) * sc_3));
    ink_tint = lerp(((s_2.style.y > 1.5) ? float3(0.09019608, 0.6117647, 0.9882353) : SELECT_TINT), HELD_TINT, k_8);
    through_lens = (isPill ? k_8 : 0.0);
    const float3 _e223 = scene(q_8, n_4);
    c_12 = _e223;
    float2 soft_1 = (((nr * PILL_SOFT) * k_8) * sc_3);
    if (isPill) {
        local_15 = (((PILL_SOFT * k_8) * tr) > 0.01);
    } else {
        local_15 = false;
    }
    bool soften = local_15;
    if (soften) {
        const float3 _e239 = scene((q_8 - soft_1), n_4);
        const float3 _e243 = scene((q_8 - (0.33 * soft_1)), n_4);
        const float3 _e248 = scene((q_8 + (0.33 * soft_1)), n_4);
        const float3 _e251 = scene((q_8 + soft_1), n_4);
        c_12 = (0.25 * (((_e239 + _e243) + _e248) + _e251));
    }
    if (isPill) {
        float2 tw = ((((float2(-(nr.y), nr.x) * LENS_TWIST) * k_8) * (1.0 - smoothstep(8.7675, LENS_TWIST_BAND, -(sd_7)))) * sc_3);
        if ((dot(tw, tw) > 0.01)) {
            bool loop_init_18 = true;
            [loop] while(true) {
                if (!loop_init_18) {
                    int _e301 = t_2;
                    t_2 = asint(asuint(_e301) + asuint(int(1)));
                }
                loop_init_18 = false;
                int _e278 = t_2;
                if ((_e278 < int(7))) {
                } else {
                    break;
                }
                {
                    int _e281 = t_2;
                    float2 d_5 = ((0.2 + (0.22 * float(_e281))) * tw);
                    float2 _e288 = split;
                    const float3 _e290 = scene((q_8 - d_5), n_4);
                    const float3 _e293 = scene((q_8 + d_5), n_4);
                    split = (_e288 + (float2(_e290.x, _e293.z) / (7.0).xx));
                }
            }
            const float3 _e306 = scene((q_8 - (0.3 * tw)), n_4);
            const float3 _e311 = scene((q_8 + (0.3 * tw)), n_4);
            float mid = (0.5 * (_e306.y + _e311.y));
            float3 _e316 = c_12;
            float _e318 = split.x;
            float _e320 = split.y;
            c_12 = lerp(_e316, float3(_e318, mid, _e320), 0.482);
        }
    }
    through_lens = 0.0;
    float3 _e326 = c_12;
    c_12 = ((_e326 * lerp(1.0, (isPill ? PILL_GAIN : KNOB_GAIN), k_8)) + (((isPill ? PILL_LIFT : KNOB_LIFT) * k_8)).xxx);
    if ((kA > 0.0)) {
        local_16 = isPill;
    } else {
        local_16 = false;
    }
    bool _e344 = local_16;
    if (_e344) {
        float dsp = ((((0.28 * disp_1) * PILL_DISP) * lerp(tr, sqrt(tr), 0.6)) * (1.0 + (1.5 * 0.6)));
        float fp = abs((1.0 - (A * dtr)));
        float2 st_1 = (((nr * clamp(fp, 0.0, 24.0)) / (3.0).xx) * sc_3);
        bool aa_1 = (fp > 1.5);
        float4 bar_2 = s_2.color;
        float2 at_3 = (ctr + ((base + (nr * S)) * sc_3));
        float zk = lerp(1.0, PILL_ZOOM, k_8);
        float ends = smoothstep(0.0, 30.0, (half_8.x - abs(pc_3.x)));
        if ((s_2.style.y > 1.5)) {
            float pitch = (bar_2.z / (s_2.style.y + 0.07));
            float tab = clamp(floor(((((p_17.x - bar_2.x) - (0.5 * bar_2.z)) / pitch) + (0.5 * s_2.style.y))), 0.0, (s_2.style.y - 1.0));
            ax = ((((bar_2.x + (0.5 * bar_2.z)) + (((tab + 0.5) - (0.5 * s_2.style.y)) * pitch)) - ctr.x) / sc_3);
        }
        sx = (pc_3.x / zk);
        if ((s_2.style.y > 1.5)) {
            float _e453 = ax;
            float _e455 = ax;
            sx = lerp(((pc_3.x * shr.x) + (((PILL_REACH * k_8) * pc_3.x) / half_8.x)), (_e453 + ((pc_3.x - _e455) / zk)), ends);
        }
        float _e460 = sx;
        float2 z_2 = ((float2(_e460, (pc_3.y / zk)) - (pc_3 * shr)) * sc_3);
        const float4 _e467 = pillContentAA(at_3, bar_2, st_1, aa_1, z_2);
        tG = (_e467 * kA);
        float4 _e470 = tG;
        tR = _e470;
        float4 _e472 = tG;
        tB = _e472;
        if (((dsp * abs(S)) > 0.05)) {
            const float4 _e485 = pillContentAA((ctr + ((base + ((nr * S) * (1.0 + dsp))) * sc_3)), bar_2, st_1, aa_1, z_2);
            tR = (_e485 * kA);
            const float4 _e494 = pillContentAA((ctr + ((base + ((nr * S) * (1.0 - dsp))) * sc_3)), bar_2, st_1, aa_1, z_2);
            tB = (_e494 * kA);
            const float4 _e505 = pillContentAA((ctr + ((base + ((nr * S) * (1.0 + (0.5 * dsp)))) * sc_3)), bar_2, st_1, aa_1, z_2);
            float4 tM1_ = (_e505 * kA);
            const float4 _e516 = pillContentAA((ctr + ((base + ((nr * S) * (1.0 - (0.5 * dsp)))) * sc_3)), bar_2, st_1, aa_1, z_2);
            float4 tM2_ = (_e516 * kA);
            float4 _e518 = tR;
            float4 _e520 = tG;
            float4 _e523 = tB;
            float4 av = (((((_e518 + tM1_) + _e520) + tM2_) + _e523) * 0.2);
            float fw = (0.75 * 0.6);
            float4 _e529 = tR;
            tR = lerp(_e529, av, fw);
            float4 _e531 = tB;
            tB = lerp(_e531, av, fw);
            float4 _e533 = tG;
            tG = lerp(_e533, av, fw);
        }
        float _e536 = c_12.x;
        float _e538 = tR.w;
        float _e543 = tR.x;
        float _e546 = c_12.y;
        float _e548 = tG.w;
        float _e553 = tG.y;
        float _e556 = c_12.z;
        float _e558 = tB.w;
        float _e563 = tB.z;
        c_12 = float3(((_e536 * (1.0 - _e538)) + _e543), ((_e546 * (1.0 - _e548)) + _e553), ((_e556 * (1.0 - _e558)) + _e563));
        float dpx = -(sd_7);
        float fr = (0.6 * (1.0 + (2.0 * 0.6)));
        float dark = (1.0 - smoothstep((0.2 * 0.75), 0.75, dpx));
        float e0_2 = (0.75 + 0.1);
        float eR = (1.0 - smoothstep(e0_2, (e0_2 + fr), dpx));
        float eG = (1.0 - smoothstep((e0_2 + (0.5 * fr)), (e0_2 + (1.5 * fr)), dpx));
        float eB = (1.0 - smoothstep((e0_2 + fr), (e0_2 + (2.0 * fr)), dpx));
        float3 fringe = ((float3((eR - eG), (eG - (0.5 * (eR + eB))), (eB - eG)) * 0.12) * (1.0 - (0.5 * 0.6)));
        float3 _e615 = c_12;
        float3 _e616 = c_12;
        float3 _e622 = c_12;
        c_12 = (lerp(_e615, (_e616 * 0.45), (((dark * kA) * 0.22) * (1.0 - (0.6 * dot(_e622, float3(0.2126, 0.7152, 0.0722)))))) + (fringe * kA));
    }
    float rw = max((((border * border) * 0.04) * short_4), 0.90000004);
    float away = (0.5 + (0.5 * dot(nr, float2(-0.8, 0.6))));
    float3 _e650 = c_12;
    c_12 = (_e650 * (1.0 - ((((isPill ? 0.0 : LENS_INNER) * k_8) * pow((1.0 - clamp((-(sd_7) / LENS_INNER_W), 0.0, 1.0)), 2.0)) * lerp(1.0, (away * 2.0), LENS_INNER_DIR))));
    float rimK = (isPill ? PILL_RIM : KNOB_RIM);
    float specK = (isPill ? PILL_SPEC : KNOB_SPEC);
    float3 _e681 = c_12;
    const float3 _e688 = pillColorOps(_e681, sd_7, nr, short_4, sat_1, lift_1, rw, ((0.1 + (border * 0.22)) * rimK), (spec_1 * specK), angle_1);
    res = _e688;
    if (!(isPill)) {
        float3 _e691 = res;
        const float3 _e692 = labelled(p_17, _e691);
        const PillOut pillout_1 = ConstructPillOut(under_4, _e692, cover_2);
        return pillout_1;
    }
    float3 d3_1 = (((-(sd_7)).xxx - float3(1.3, 2.4, 3.6)) / (1.3).xxx);
    float corner = (0.03 + (0.97 * clamp((2.2 * abs((nr.x * nr.y))), 0.0, 1.0)));
    float3 _e717 = res;
    res = (_e717 + ((((exp((-(d3_1) * d3_1)) * float3(0.45, 0.9, 1.0)) * PILL_IRIS) * corner) * k_8));
    if ((s_2.style.y > 1.5)) {
        if ((kA < 1.0)) {
            blur_radius = REST_BLUR;
            const float3 _e739 = scene(p_17, n_4);
            blur_radius = BAR_BLUR;
            float y_7 = dot(_e739, float3(0.2126, 0.7152, 0.0722));
            float3 frost = ((lerp((y_7).xxx, _e739, REST_SAT) * REST_GAIN) + (-0.0485).xxx);
            float3 _e755 = res;
            res = lerp(_e755, clamp(frost, (0.0).xxx, (1.0).xxx), (1.0 - kA));
        }
    } else {
        float3 _e764 = res;
        res = (_e764 * (1.0 - (0.78 * (1.0 - kA))));
    }
    const float4 _e772 = label(p_17);
    const float4 _e773 = selected(_e772);
    float3 _e774 = res;
    res = lerp(_e774, _e773.xyz, (_e773.w * (1.0 - kA)));
    float3 _e781 = res;
    const PillOut pillout_2 = ConstructPillOut(under_4, _e781, cover_2);
    return pillout_2;
}

float4 vs(uint i : SV_VertexID) : SV_Position
{
    float2 p_18 = float2(float(((i << 1u) & 2u)), float((i & 2u)));
    return float4(((p_18 * 2.0) - (1.0).xx), 0.0, 1.0);
}

float4 fs(FragmentInput_fs fragmentinput_fs) : SV_Target0
{
    naga_wall_size = NagaDimensions2D(wall);
    float4 pos = float4(fragmentinput_fs.pos_1.xyz, 1.0 / fragmentinput_fs.pos_1.w);
    float3 c = (float3)0;
    float covered = 0.0;
    float3 out_labels = (0.0).xxx;
    uint i_1 = 0u;
    bool local = (bool)0;

    float2 p_19 = pos.xy;
    float _e4 = G.count;
    uint n_9 = min(naga_f2u32(_e4), 96u);
    const float3 _e8 = scene(p_19, n_9);
    c = _e8;
    bool loop_init_19 = true;
    [loop] while(true) {
        if (!loop_init_19) {
            uint _e49 = i_1;
            i_1 = (_e49 + 1u);
        }
        loop_init_19 = false;
        uint _e17 = i_1;
        if ((_e17 < n_9)) {
        } else {
            break;
        }
        {
            uint _e21 = i_1;
            Slab s_6 = G.slabs[_e21];
            if ((s_6.style.x != 3.0)) {
                continue;
            }
            if ((s_6.style.y < 0.5)) {
                local = (s_6.style.w <= 0.001);
            } else {
                local = false;
            }
            bool _e39 = local;
            if (_e39) {
                continue;
            }
            float3 _e40 = c;
            const PillOut _e41 = pillLens(p_19, s_6, n_9, _e40);
            c = _e41.under;
            if ((_e41.cover > 0.0)) {
                out_labels = _e41.c;
                covered = _e41.cover;
            }
        }
    }
    float3 _e51 = c;
    const float3 _e52 = labelled(p_19, _e51);
    float3 _e53 = out_labels;
    float _e54 = covered;
    return float4(lerp(_e52, _e53, _e54), 1.0);
}
