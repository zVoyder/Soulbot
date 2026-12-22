#define SOULBOT_QWENTTS_NO_ENTRY
#include "soulbot_qwentts_sidecar.cpp"
#undef SOULBOT_QWENTTS_NO_ENTRY
#include <cassert>
static std::string synthetic(size_t samples) {
    std::string bytes(samples*4,'0');
    bytes.replace(0,4,"0002");
    return bytes;
}
int main() {
    std::vector<float> decoded;
    assert(!decodeReference(synthetic(71999),decoded));
    assert(decodeReference(synthetic(72000),decoded) && decoded.size()==72000);
    assert(decodeReference(synthetic(720000),decoded) && decoded.size()==720000);
    assert(!decodeReference(synthetic(720001),decoded));
    assert(!decodeReference(synthetic(72000)+"n",decoded));
    auto nonhex=synthetic(72000);nonhex[3]='g';
    assert(!decodeReference(nonhex,decoded));
    assert(!decodeReference(std::string(72000*4,'0'),decoded));
    assert(maxRequest==3000000&&maxSpeechSamples==720000);
}
