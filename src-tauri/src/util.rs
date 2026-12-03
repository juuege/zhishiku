// 最小工具集：自写 LCG 伪随机（无 rand 依赖）。
pub struct Lcg(u64);

impl Lcg {
    pub fn new(seed: u64) -> Self {
        Lcg(seed ^ 0x9E3779B97F4A7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    pub fn below(&mut self, bound_exclusive: u64) -> u64 {
        if bound_exclusive == 0 {
            return 0;
        }
        self.next_u64() % bound_exclusive
    }
}
