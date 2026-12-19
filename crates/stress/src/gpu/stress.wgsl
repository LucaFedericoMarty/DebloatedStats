// Full load on a graphics card: whole numbers, fractions and memory, all checked.
// Every loop has a fixed length, so a piece of work always ends.
//
// `ANSWERS`, the right results of `whole_numbers`, is added by gpu/mod.rs.

const CLASSES = 16u;
const ROUNDS = 16u;
const STEPS = 24u;

struct Plan {
    // Number of vec4s in `memory`, a power of two.
    memory_length: u32,
    // Moves every piece of work to another part of the memory.
    offset: u32,
    // 1 to write down the results of `fractions` instead of checking them.
    learn: u32,
    unused: u32,
}

struct Tally {
    done: atomic<u32>,
    wrong_whole_numbers: atomic<u32>,
    wrong_fractions: atomic<u32>,
    wrong_memory: atomic<u32>,
    learned: array<u32, 64>,
}

@group(0) @binding(0) var<uniform> plan: Plan;
@group(0) @binding(1) var<storage, read_write> memory: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read> expected_fractions: array<u32, 16>;
@group(0) @binding(3) var<storage, read_write> tally: Tally;

// What belongs at one place in memory.
fn pattern(i: u32) -> vec4<u32> {
    let mixed = (i ^ (i >> 15u)) * 0x2c1b3c6du;
    return vec4<u32>(mixed, ~mixed, i, mixed ^ 0xaaaaaaaau);
}

@compute @workgroup_size(64)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
    for (var k = 0u; k < 16u; k++) {
        let i = (id.x * 16u + k + plan.offset) & (plan.memory_length - 1u);
        memory[i] = pattern(i);
    }
}

// Every step can be undone, so a wrong bit is never forgotten. The same
// calculation is in gpu/mod.rs.
fn whole_numbers(start: u32, rounds: u32) -> u32 {
    var v = start;
    for (var i = 0u; i < rounds; i++) {
        v = (v ^ (v >> 15u)) * 0x2c1b3c6du;
        v = (v ^ (v >> 12u)) * 0x297a2d39u + 0x9e3779b9u;
    }
    return v;
}

@compute @workgroup_size(64)
fn work(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    let input = local % CLASSES;
    var whole = input + 1u;
    var memory_ok = true;

    // Vectors that turn by half a radian in every step. Each is added to a
    // checksum before it is used, as rounding can hide an error later.
    let c = 0.87758255;
    let s = 0.47942555;
    let start = vec4<f32>(1.0, 1.25, 1.5, 1.75) + f32(input) * 0.015625;
    var ax = start;
    var ay = start.yzwx;
    var bx = start.zwxy;
    var by = start.wxyz;
    var sum = vec4<u32>(input);

    let place = id.x * ROUNDS + plan.offset;
    for (var round = 0u; round < ROUNDS; round++) {
        let i = (place + round) & (plan.memory_length - 1u);
        memory_ok = memory_ok && all(memory[i] == pattern(i));
        whole = whole_numbers(whole, 2u);
        for (var step = 0u; step < STEPS; step++) {
            sum = ((sum << vec4(5u)) | (sum >> vec4(27u))) + bitcast<vec4<u32>>(ax);
            sum = ((sum << vec4(5u)) | (sum >> vec4(27u))) + bitcast<vec4<u32>>(by);
            let new_ax = c * ax - s * ay;
            ay = s * ax + c * ay;
            ax = new_ax;
            let new_bx = c * bx - s * by;
            by = s * bx + c * by;
            bx = new_bx;
        }
    }
    sum ^= bitcast<vec4<u32>>(ax) ^ (bitcast<vec4<u32>>(ay) << vec4(1u));
    sum ^= (bitcast<vec4<u32>>(bx) << vec4(2u)) ^ (bitcast<vec4<u32>>(by) << vec4(3u));
    let fractions = whole_numbers(sum.x, 1u) ^ whole_numbers(sum.y + 1u, 1u)
        ^ whole_numbers(sum.z + 2u, 1u) ^ whole_numbers(sum.w + 3u, 1u);

    if plan.learn == 1u {
        tally.learned[local] = fractions;
    } else if fractions != expected_fractions[input] {
        atomicAdd(&tally.wrong_fractions, 1u);
    }
    if whole != ANSWERS[input] {
        atomicAdd(&tally.wrong_whole_numbers, 1u);
    }
    if !memory_ok {
        atomicAdd(&tally.wrong_memory, 1u);
    }
    atomicAdd(&tally.done, 1u);
}
