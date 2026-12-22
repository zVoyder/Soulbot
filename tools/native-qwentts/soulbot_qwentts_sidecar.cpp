// SPDX-License-Identifier: MIT
// Prototype: local stdio transport for pinned qwentts ABI 6. No sockets/files from requests.
#include "qwen.h"
#include "yyjson.h"
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <set>
#include <string>
#include <string_view>
#include <vector>
#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <fcntl.h>
#include <io.h>
#endif
static_assert(QT_ABI_VERSION == 6, "Review qwentts ABI before updating.");

namespace {
constexpr uint32_t maxRequest = 3'000'000;  // 30 seconds mono PCM16/24k in hexadecimal plus object metadata.
constexpr int maxRefSamples = 720'000;
constexpr size_t maxSpeechSamples = 24'000 * 30; // maximum per request, target is short Talk sentences.
constexpr uint8_t READY=1, PCM=2, DONE=3, ERROR_TAG=4;

void put32(uint8_t *p,uint32_t n) { for(int i=0;i<4;i++) p[i]=uint8_t(n>>(8*i)); }
void put64(uint8_t *p,uint64_t n) { for(int i=0;i<8;i++) p[i]=uint8_t(n>>(8*i)); }
uint32_t get32(const uint8_t *p) { return uint32_t(p[0])|uint32_t(p[1])<<8|uint32_t(p[2])<<16|uint32_t(p[3])<<24; }

bool writeFrame(uint8_t tag,uint64_t id,const void *payload=nullptr,uint32_t len=0) {
    std::array<uint8_t,13> head{};
    put32(head.data(),len+9u);head[4]=tag;put64(head.data()+5,id);
    return std::fwrite(head.data(),1,head.size(),stdout)==head.size()
        && (!len || std::fwrite(payload,1,len,stdout)==len) && std::fflush(stdout)==0;
}
bool errorFrame(uint64_t id,const char *code) {
    return writeFrame(ERROR_TAG,id,code,static_cast<uint32_t>(std::strlen(code)));
}
void noLog(enum qt_log_level,const char *,void *) {}

bool text(yyjson_val *object, const char *key, std::string &out, size_t limit, bool optional=false) {
    auto *field=yyjson_obj_get(object,key);
    if(!field && optional) { out.clear(); return true; }
    if(!yyjson_is_str(field)) return false;
    auto len=yyjson_get_len(field);
    if((len==0 && !optional)||len>limit) return false;
    out.assign(yyjson_get_str(field),len);
    for(unsigned char c: out) if(c<0x20 || c==0x7f) return false;
    if(!optional && out.find_first_not_of(' ')==std::string::npos) return false;
    return true;
}
bool keys(yyjson_val *object, const std::set<std::string> &allowed) {
    yyjson_obj_iter iter=yyjson_obj_iter_with(object);
    std::set<std::string> observed;
    while(auto *key=yyjson_obj_iter_next(&iter)) {
        std::string name(yyjson_get_str(key),yyjson_get_len(key));
        if(!allowed.count(name) || !observed.insert(name).second) return false;
    }
    return true;
}
int hex(char c) {
    if(c>='0' && c<='9')return c-'0';
    if(c>='a' && c<='f')return 10+c-'a';
    if(c>='A' && c<='F')return 10+c-'A';
    return -1;
}
bool decodeReference(const std::string &encoded,std::vector<float> &out) {
    if(encoded.size()%4 || encoded.size()/4<72'000 || encoded.size()/4>maxRefSamples)return false;
    out.resize(encoded.size()/4);
    int peak=0;
    for(size_t i=0;i<out.size();++i) {
        auto pos=i*4;
        int a=hex(encoded[pos]),b=hex(encoded[pos+1]),c=hex(encoded[pos+2]),d=hex(encoded[pos+3]);
        if(a<0||b<0||c<0||d<0)return false;
        int raw=((c*16+d)<<8)|(a*16+b);
        if(raw>=32768)raw-=65536;
        peak=std::max(peak,std::abs(raw));
        out[i]=static_cast<float>(raw)/32768.0f;
    }
    return peak>=100;
}

struct Sink { uint64_t id; size_t sampleCount=0; bool broke=false; };
bool sendChunk(const float *samples,int count,void *data) {
    auto &s=*static_cast<Sink*>(data);
    if(!samples || count<=0 || count>24'000 || s.sampleCount+size_t(count)>maxSpeechSamples) {
        s.broke=true;return false;
    }
    // Verified public ABI outputs no more than 8 80ms frames at a time.
    // Fixed upper bound allows input validation with no unbounded allocations.
    std::array<uint8_t,48'000> buf{};
    for(int k=0;k<count;++k) {
        if(!std::isfinite(samples[k])) {s.broke=true;return false;}
        float clipped=std::clamp(samples[k],-1.0f,32767.0f/32768.0f);
        auto bits=uint16_t(int(std::lround(clipped*32768.0f)));
        buf[k*2]=uint8_t(bits);buf[k*2+1]=uint8_t(bits>>8);
    }
    s.sampleCount+=size_t(count);
    if(!writeFrame(PCM,s.id,buf.data(),uint32_t(count*2))) {s.broke=true;return false;}
    return true;
}


// Best-effort overwrite of owned raw/latent buffers before returning them to
// allocators. The backend may retain scratch copies until the child exits.
void wipe(void *data,size_t bytes) {
    volatile unsigned char *p=static_cast<volatile unsigned char*>(data);
    while(bytes--)*p++=0;
}

struct RawReference {
    std::string hexPcm;
    std::vector<float> samples;
    ~RawReference(){wipe(hexPcm.data(),hexPcm.size());wipe(samples.data(),samples.size()*sizeof(float));}
};

struct PreparedReference {
    qt_voice_ref latents{};
    std::string transcript;
    PreparedReference()=default;
    PreparedReference(const PreparedReference &)=delete;
    PreparedReference &operator=(const PreparedReference &)=delete;
    ~PreparedReference(){clear();}

    bool hasEmbedding() const {
        return latents.ref_spk_emb && latents.ref_spk_dim>0 && latents.ref_spk_dim<=8192;
    }
    bool hasCodes() const {
        return latents.ref_codes && latents.num_codebooks>0 && latents.num_codebooks<=64
            && latents.ref_T>0 && latents.ref_T<=400;
    }
    void dropCodes() {
        if(hasCodes())wipe(latents.ref_codes,size_t(latents.ref_T)*size_t(latents.num_codebooks)*sizeof(int32_t));
        // No transcript means embedding-only. The backend owns the allocations;
        // free codes through its ABI, not the host's Windows CRT allocator.
        if(latents.ref_codes) {
            qt_voice_ref codes{};
            codes.ref_codes=latents.ref_codes;
            qt_voice_ref_free(&codes);
        }
        latents.ref_codes=nullptr;latents.ref_T=0;latents.num_codebooks=0;
    }
    void clear() {
        wipe(transcript.data(),transcript.size());
        transcript.clear();
        if(hasEmbedding())wipe(latents.ref_spk_emb,size_t(latents.ref_spk_dim)*sizeof(float));
        if(hasCodes())wipe(latents.ref_codes,size_t(latents.ref_T)*size_t(latents.num_codebooks)*sizeof(int32_t));
        qt_voice_ref_free(&latents);
    }
};

bool invoke(qt_context *engine,bool isBase,PreparedReference &reference,yyjson_val *obj) {
    if(!yyjson_is_obj(obj)) {if(isBase)reference.clear();return errorFrame(0,"invalid-request");}
    std::string op;
    if(!text(obj,"op",op,24)) {if(isBase)reference.clear();return errorFrame(0,"invalid-request");}
    // Always invalidate the former sample first, even if new preparation fails.
    if(isBase && (op=="prepare" || op=="clear_reference"))reference.clear();
    auto *idValue=yyjson_obj_get(obj,"id");
    uint64_t id=yyjson_get_uint(idValue);
    if(!yyjson_is_uint(idValue) || id==0 || id>9007199254740991ULL){
        if(isBase)reference.clear();
        return errorFrame(0,"invalid-request");
    }
    static const std::set<std::string> customKeys{"id","op","text","language","speaker"};
    static const std::set<std::string> prepareKeys{"id","op","reference_text","ref_pcm16le_hex"};
    static const std::set<std::string> cloneKeys{"id","op","text","language"};
    static const std::set<std::string> clearKeys{"id","op"};

    if(isBase && op=="clear_reference") {
        return keys(obj,clearKeys)?writeFrame(DONE,id):errorFrame(id,"invalid-request");
    }
    if(isBase && op=="prepare") {
        RawReference raw;
        if(!keys(obj,prepareKeys) || !text(obj,"reference_text",reference.transcript,1500,true)
            || !text(obj,"ref_pcm16le_hex",raw.hexPcm,maxRefSamples*4u)
            || !decodeReference(raw.hexPcm,raw.samples)) {
            reference.clear();
            return errorFrame(id,"invalid-reference");
        }
        if(reference.transcript.find_first_not_of(' ')==std::string::npos) {
            wipe(reference.transcript.data(),reference.transcript.size());
            reference.transcript.clear();
        }
        if(qt_extract_voice_ref(engine,raw.samples.data(),int(raw.samples.size()),&reference.latents)!=QT_STATUS_OK
            || !reference.hasEmbedding() || !reference.hasCodes()
            || reference.latents.num_codebooks!=qt_num_codebooks(engine)) {
            reference.clear();
            return errorFrame(id,"reference-prepare-failed");
        }
        if(reference.transcript.empty())reference.dropCodes();
        return writeFrame(DONE,id);
    }

    if(isBase) {
        if(op!="speak_clone" || !keys(obj,cloneKeys)){
            reference.clear();
            return errorFrame(id,"invalid-request");
        }
        if(!reference.hasEmbedding())return errorFrame(id,"reference-not-prepared");
    }
    std::string utterance,locale,speaker;
    if(!text(obj,"text",utterance,800)||!text(obj,"language",locale,16,true))return errorFrame(id,"invalid-request");
    if(locale.empty())locale="auto";
    static const std::set<std::string> langs{"auto","chinese","english","japanese","korean","german","french","russian","portuguese","spanish","italian"};
    if(!langs.count(locale))return errorFrame(id,"invalid-language");
    if(!isBase) {
        if(op!="speak" || !keys(obj,customKeys) || !text(obj,"speaker",speaker,24))return errorFrame(id,"invalid-request");
        bool supported=false;
        for(int k=0;k<qt_n_speakers(engine);++k)if(speaker==qt_speaker_name(engine,k))supported=true;
        if(!supported)return errorFrame(id,"invalid-speaker");
    }
    qt_tts_params p;qt_tts_default_params(&p);
    p.text=utterance.c_str();p.lang=locale.c_str();p.max_new_tokens=360;
    if(isBase) {
        p.ref_spk_emb=reference.latents.ref_spk_emb;
        p.ref_spk_dim=reference.latents.ref_spk_dim;
        if(!reference.transcript.empty()) {
            p.ref_codes=reference.latents.ref_codes;
            p.ref_T=reference.latents.ref_T;
            p.ref_text=reference.transcript.c_str();
        }
    } else p.speaker=speaker.c_str();
    Sink sink{id};
    p.on_chunk=sendChunk;p.on_chunk_user_data=&sink;
    qt_audio out{};
    auto status=qt_synthesize(engine,&p,&out);
    qt_audio_free(&out);
    if(sink.broke || status!=QT_STATUS_OK || !sink.sampleCount) {
        if(isBase)reference.clear();
        return errorFrame(id,"synthesis-failed");
    }
    return writeFrame(DONE,id);
}

}

static int sidecar_main(int argc,char **argv) {
#ifdef _WIN32
    if(_setmode(_fileno(stdin),_O_BINARY)==-1||_setmode(_fileno(stdout),_O_BINARY)==-1)return 64;
#endif
    // Native host chooses these arguments from verified installed package and profile;
    // request JSON has no paths, files, URLs, downloads or arbitrary device settings.
    if(argc!=5)return 64;
    std::string_view profile(argv[1]),device(argv[4]);
    if((profile!="custom"&&profile!="base")||(device!="CPU"&&device!="CUDA0"&&device!="Vulkan0"&&device!="Vulkan1"&&device!="auto"))return 64;
    qt_log_set(noLog,nullptr);
    qt_init_params p;qt_init_default_params(&p);
    p.talker_path=argv[2];p.codec_path=argv[3];p.device=device=="auto"?nullptr:argv[4];p.max_batch=1;
    auto *engine=qt_init(&p);
    if(!engine){errorFrame(0,"init-failed");return 66;}
    bool isBase=profile=="base";
    auto *model=qt_model_type(engine);
    if(!model || std::string_view(model)!=(isBase?"base":"custom_voice")) {
        errorFrame(0,"model-profile-mismatch");qt_free(engine);return 66;
    }
    int result=0;
    PreparedReference reference;
    const char version[]="{\"protocol\":1,\"encoding\":\"pcm16le\",\"rate\":24000,\"channels\":1}";
    if(!writeFrame(READY,0,version,sizeof(version)-1))result=74;
    while(!result) {
        std::array<uint8_t,4> header{};
        size_t got=std::fread(header.data(),1,header.size(),stdin);
        if(got==0 && std::feof(stdin))break;
        if(got!=header.size()){result=65;break;}
        auto length=get32(header.data());
        if(!length||length>maxRequest){errorFrame(0,"invalid-frame");result=65;break;}
        std::vector<char> body(size_t(length)+YYJSON_PADDING_SIZE,0);
        if(std::fread(body.data(),1,length,stdin)!=length){wipe(body.data(),body.size());result=65;break;}
        yyjson_doc *doc=yyjson_read_opts(body.data(),length,YYJSON_READ_INSITU,nullptr,nullptr);
        if(!doc && isBase)reference.clear();
        bool ok=doc?invoke(engine,isBase,reference,yyjson_doc_get_root(doc)):errorFrame(0,"invalid-json");
        if(doc)yyjson_doc_free(doc);
        wipe(body.data(),body.size());
        if(!ok)result=74;
    }
    reference.clear();
    qt_free(engine);
    return result;
}

#ifndef SOULBOT_QWENTTS_NO_ENTRY
#ifdef _WIN32
// Rust's Command sends Unicode argv. Qwen/GGML use UTF-8 filenames and
// ggml_fopen converts them to wide filenames on Windows.
int wmain(int argc,wchar_t **argv) {
    if(argc!=5)return 64;
    std::vector<std::string> utf8;
    utf8.reserve(size_t(argc));
    for(int i=0;i<argc;++i) {
        int bytes=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,argv[i],-1,nullptr,0,nullptr,nullptr);
        if(bytes<=0)return 64;
        std::string value(size_t(bytes),'\0');
        if(WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,argv[i],-1,value.data(),bytes,nullptr,nullptr)!=bytes)return 64;
        value.resize(size_t(bytes-1));
        utf8.push_back(std::move(value));
    }
    std::vector<char*> paths;
    for(auto &arg:utf8)paths.push_back(arg.data());
    return sidecar_main(argc,paths.data());
}
#else
int main(int argc,char **argv){return sidecar_main(argc,argv);}
#endif
#endif
