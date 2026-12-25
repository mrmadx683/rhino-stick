// Windows-only, instance-scoped driver selection. No package installation from user paths.
#define UNICODE
#define _UNICODE
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <setupapi.h>
#include <newdev.h>
#include <cfgmgr32.h>
#include <initguid.h>
#include <devpkey.h>
#include <string>
#include <vector>

namespace {
using S = std::wstring;
const wchar_t guid[] = L"{1826518b-e8a1-4072-93f1-15b424bd39f5}\0";
bool same(const S& a, const S& b) { return !_wcsicmp(a.c_str(), b.c_str()); }
void require(bool ok, DWORD code = ERROR_INVALID_DATA) {
    if (!ok) throw code ? code : DWORD(ERROR_GEN_FAILURE);
}
void check(BOOL ok) { if (!ok) require(false, GetLastError()); }
struct Set {
    HDEVINFO h = SetupDiCreateDeviceInfoList(nullptr, nullptr);
    Set() { check(h != INVALID_HANDLE_VALUE); }
    ~Set() { SetupDiDestroyDeviceInfoList(h); }
};
struct Key {
    HKEY h;
    ~Key() { if (h != INVALID_HANDLE_VALUE) RegCloseKey(h); }
    S read(const wchar_t* name) {
        wchar_t buf[512]{};
        DWORD n = sizeof(buf);
        LONG e = RegGetValue(h, nullptr, name, RRF_RT_REG_SZ, nullptr, buf, &n);
        require(!e,e);
        return buf;
    }
};
S find(const S& hw) {
    ULONG n = 0;
    constexpr ULONG flags = CM_GETIDLIST_FILTER_PRESENT;
    require(CM_Get_Device_ID_List_Size(&n,nullptr,flags) == CR_SUCCESS);
    std::vector<wchar_t> ids(n+2);
    require(CM_Get_Device_ID_List(nullptr,ids.data(),n,flags) == CR_SUCCESS);
    S result;
    const S redirected=hw.substr(0,hw.size()-6)+(hw.find(L"PID_2215")!=S::npos?
        L"&REV_0057":L"&REV_0077")+hw.substr(hw.size()-6);
    for (auto p=ids.data(); *p; p+=wcslen(p)+1) {
        const S instance(p);
        const auto split=instance.find_last_of(L'\\');
        const S name=instance.substr(0,split);
        if (split!=S::npos && (same(name,hw) || same(name,redirected))) {
            require(result.empty(), ERROR_DUP_NAME);
            result=p;
        }
    }
    require(!result.empty(),ERROR_NOT_FOUND);
    return result;
}
S inf_path(const S& name) {
    wchar_t root[MAX_PATH]{};
    auto n=GetSystemWindowsDirectory(root,MAX_PATH);
    require(n && n<MAX_PATH);
    return S(root)+L"\\INF\\"+name;
}
S package(const S& name) {
    wchar_t path[1024]{};
    check(SetupGetInfDriverStoreLocation(inf_path(name).c_str(),nullptr,nullptr,path,_countof(path),nullptr));
    return path;
}
bool oem(const S& s) {
    return s.size()>7 && s.size()<20 && same(s.substr(0,3),L"oem") &&
        same(s.substr(s.size()-4),L".inf") && s.find_first_not_of(L"0123456789",3)==s.size()-4;
}
S version(ULONGLONG v) {
    return std::to_wstring(v>>48)+L"."+std::to_wstring((v>>32)&65535)+L"."+
           std::to_wstring((v>>16)&65535)+L"."+std::to_wstring(v&65535);
}

struct Device {
    Set set;
    SP_DEVINFO_DATA dev{};
    SP_DRVINFO_DATA driver{};
    S hw,id,revision,inf,ver,provider,native,service;
    bool bulk, registered=false, ready=false, unbound=false;
    ULONG problem=0;
    int mi;
    Device(unsigned slot) {
        require(slot<6);
        mi=slot%3;
        bulk=mi==1;
        hw=S(bulk?L"USB":L"HID")+L"\\VID_0738&PID_"+(slot<3?L"2215":L"A215")+L"&MI_0"+std::to_wstring(mi);
        native=bulk?L"winusb.inf":L"input.inf";
        id=find(hw);
        dev.cbSize=sizeof(dev);
        check(SetupDiOpenDeviceInfo(set.h,id.c_str(),nullptr,0,&dev));
        revision=property(SPDRP_HARDWAREID);
        S prefix=hw.substr(0,hw.size()-6)+L"&REV_";
        require(revision.size()==prefix.size()+10 && same(revision.substr(0,prefix.size()),prefix)
            && same(revision.substr(prefix.size()+4),hw.substr(hw.size()-6))
            && revision.substr(prefix.size(),4).find_first_not_of(L"0123456789abcdefABCDEF")==S::npos);
        const auto model=id.substr(0,id.find_last_of(L'\\'));
        require(same(model,hw) || same(model,revision));
        ULONG status=0;
        require(CM_Get_DevNode_Status(&status,&problem,dev.DevInst,0)==CR_SUCCESS);
        ready=(status&DN_STARTED) && !(status&DN_HAS_PROBLEM);
        service=property(SPDRP_SERVICE);
        if (bulk) registered=registration(0);
        Key k{SetupDiOpenDevRegKey(set.h,&dev,DICS_FLAG_GLOBAL,0,DIREG_DRV,KEY_QUERY_VALUE)};
        if (bulk && problem==CM_PROB_FAILED_INSTALL && service.empty() && property(SPDRP_DRIVER).empty()) {
            unbound=true;
            inf=L"none";
            ver=L"0";
            return;
        }
        check(k.h!=INVALID_HANDLE_VALUE);
        inf=k.read(L"InfPath");
        ver=k.read(L"DriverVersion");
        provider=k.read(L"ProviderName");
        if (ready && same(inf,native)) {
            wchar_t stack[4096]{};
            DEVPROPTYPE type=0;
            check(SetupDiGetDeviceProperty(set.h,&dev,&DEVPKEY_Device_Stack,&type,
                reinterpret_cast<PBYTE>(stack),sizeof(stack)-4,nullptr,0));
            require(type==DEVPROP_TYPE_STRING_LIST);
            bool active=false;
            for (auto p=stack;*p;p+=wcslen(p)+1) {
                if (same(p,bulk?L"\\Driver\\WinUSB":L"\\Driver\\HidUsb")) active=true;
                if (!_wcsnicmp(p,L"\\Driver\\Sai",11)) ready=false;
            }
            ready=ready && active;
        }
    }
    S property(DWORD key) {
        wchar_t buf[1024]{};
        if (!SetupDiGetDeviceRegistryProperty(set.h,&dev,key,nullptr,(PBYTE)buf,sizeof(buf),nullptr)) {
            if (key!=SPDRP_HARDWAREID && GetLastError()==ERROR_INVALID_DATA) return L"";
            check(FALSE);
        }
        return buf;
    }
    // 0 read, 1 register, -1 remove our exact single GUID.
    bool registration(int action) {
        Key k{SetupDiOpenDevRegKey(set.h,&dev,DICS_FLAG_GLOBAL,0,DIREG_DEV,
            KEY_QUERY_VALUE|(action?KEY_SET_VALUE:0))};
        check(k.h!=INVALID_HANDLE_VALUE);
        require(RegQueryValueEx(k.h,L"DeviceInterfaceGUID",nullptr,nullptr,nullptr,nullptr)==ERROR_FILE_NOT_FOUND,ERROR_ALREADY_EXISTS);
        wchar_t value[_countof(guid)]{};
        DWORD type=0,n=sizeof(value);
        auto name=L"DeviceInterfaceGUIDs";
        LONG e=RegQueryValueEx(k.h,name,nullptr,&type,(PBYTE)value,&n);
        bool present=e==ERROR_SUCCESS;
        require(e==ERROR_FILE_NOT_FOUND || (present && type==REG_MULTI_SZ && n==sizeof(guid)
            && !value[_countof(value)-1] && !value[_countof(value)-2] && same(value,guid)),ERROR_ALREADY_EXISTS);
        if (action && present!=(action>0)) {
            e=action>0?RegSetValueEx(k.h,name,0,REG_MULTI_SZ,(const BYTE*)guid,sizeof(guid)):RegDeleteValue(k.h,name);
            require(!e,e);
        }
        return present;
    }
    bool microsoft() const {
        return same(inf,native) && same(provider,L"Microsoft") && (bulk?same(service,L"WinUSB"):service.empty());
    }
    bool legacy() const { return oem(inf) && same(provider,L"Saitek"); }
    S identity() const { return id+L"|"+revision+L"|"; }
    S token() const { return identity()+inf+L"|"+ver+(registered?L"|1":L"|0"); }

    Set selection;
    SP_DEVINFO_DATA target{};
    void select(const S& name,const S& expected) {
        bool ms=same(name,native);
        require(ms || oem(name));
        auto h=selection.h;
        target.cbSize=sizeof(target);
        if (!bulk) check(SetupDiOpenDeviceInfo(h,id.c_str(),nullptr,0,&target));
        auto node=bulk?nullptr:&target;
        SP_DEVINSTALL_PARAMS p{};
        p.cbSize=sizeof(p);
        check(SetupDiGetDeviceInstallParams(h,node,&p));
        p.Flags|=DI_QUIETINSTALL;
        p.FlagsEx|=DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
        S path=inf_path(name);
        if (bulk) {
            p.Flags|=DI_ENUMSINGLEINF;
            require(path.size()<MAX_PATH);
            wcscpy_s(p.DriverPath,path.c_str());
        }
        check(SetupDiSetDeviceInstallParams(h,node,&p));
        DWORD kind=bulk?SPDIT_CLASSDRIVER:SPDIT_COMPATDRIVER;
        check(SetupDiBuildDriverInfoList(h,node,kind));
        if (bulk) check(SetupDiOpenDeviceInfo(h,id.c_str(),nullptr,DIOD_INHERIT_CLASSDRVS,&target));
        require(target.DevInst==dev.DevInst);
        SP_DRVINFO_DATA candidate{};
        candidate.cbSize=sizeof(candidate);
        int matches=0;
        for (DWORD i=0;SetupDiEnumDriverInfo(h,&target,kind,i,&candidate);++i) {
            alignas(SP_DRVINFO_DETAIL_DATA) BYTE buf[16384]{};
            auto d=(PSP_DRVINFO_DETAIL_DATA)buf;
            d->cbSize=sizeof(*d);
            check(SetupDiGetDriverInfoDetail(h,&target,&candidate,d,sizeof(buf),nullptr));
            if (!same(d->InfFileName,path) || !same(candidate.ProviderName,ms?L"Microsoft":L"Saitek")) continue;
            if (!same(d->SectionName,bulk?(ms?L"WINUSB":L"USB_INST"):(ms?L"HID_Raw_Inst":L"HID_Inst"))) continue;
            S match=ms?(bulk?L"USB\\MS_COMP_WINUSB":mi?L"HID_DEVICE_UPR:FF00-FFFF":L"HID_DEVICE_SYSTEM_GAME"):hw;
            if (!same(d->HardwareID,match) && !(ms && !bulk && d->CompatIDsLength && d->CompatIDsOffset
                && same(d->HardwareID+d->CompatIDsOffset,match))) continue;
            if (!ms && version(candidate.DriverVersion)!=expected) continue;
            driver=candidate;
            ++matches;
        }
        require(GetLastError()==ERROR_NO_MORE_ITEMS && matches==1,ERROR_NO_MATCH);
        check(SetupDiSetSelectedDriver(h,&target,&driver));
    }
};

// The elevated process never opens a user-supplied file. Reconstruct both
// candidates from the live instance and the Windows Driver Store each time.
S run(unsigned slot,unsigned action,const S& record) {
    Device d(slot);
    if (!action) {
        S state=L"unsupported";
        S source;
        if (d.microsoft()) state=!d.ready?L"restart":d.bulk&&!d.registered?L"guid":L"ready";
        else if (d.unbound && !d.registered) state=L"missing";
        else if (d.legacy()) {
            source=package(d.inf);
            state=L"legacy";
        }
        return d.token()+L"|"+state+L"|"+source+L"|"+std::to_wstring(d.problem);
    }
    require(action<=4 && record.size()<640 && same(record.substr(0,d.identity().size()),d.identity()));
    // 1/2 validate setup/restore, 3/4 execute after elevation.
    bool undo=action%2==0;
    auto start=d.identity().size();
    auto split=record.find(L'|',start);
    require(split!=S::npos && record.size()>split+3 && record[record.size()-2]==L'|' &&
        (record.back()==L'0'||record.back()==L'1'));
    S old=record.substr(start,split-start);
    S ver=record.substr(split+1,record.size()-split-3);
    bool had=record.back()==L'1';
    bool empty=old==L"none";
    bool guidOnly=same(old,d.native);
    require(!had || d.bulk);
    require((empty && d.bulk && !had && ver==L"0") || (guidOnly && d.bulk && !had) || oem(old));
    if (undo) require(d.microsoft() && (!d.bulk || d.registered) && (!guidOnly || ver==d.ver));
    else require(same(d.token(),record) && (d.legacy() || d.unbound || (guidOnly && d.microsoft() && d.ready)));
    Device original(slot);
    require(same(original.token(),d.token()));
    if (!empty && !guidOnly) original.select(old,ver);
    d.select(d.native,L"");
    if (action<=2) return oem(old)?package(old):L"";
    Device fresh(slot);
    require(same(fresh.token(),d.token()) && fresh.dev.DevInst==d.dev.DevInst);
    bool edit=d.bulk && !had;
    if (edit) require(fresh.registration(undo?-1:1)==undo);
    BOOL reboot=FALSE;
    auto& chosen=undo && !guidOnly?original:d;
    BOOL ok=undo && empty?
        DiInstallDevice(nullptr,d.set.h,&d.dev,nullptr,DIIDFLAG_INSTALLNULLDRIVER,&reboot):
        DiInstallDevice(nullptr,chosen.selection.h,&chosen.target,&chosen.driver,0,&reboot);
    if (!ok) {
        auto err=GetLastError();
        if (edit) fresh.registration(undo?1:-1);
        require(false,err);
    }
    if (reboot) throw DWORD(ERROR_SUCCESS_REBOOT_REQUIRED);
    return L"";
}
}

extern "C" DWORD rhino_driver(unsigned slot,unsigned action,const wchar_t* token,wchar_t* out,unsigned capacity) noexcept {
    try {
        S result=run(slot,action,token);
        require(result.size()<capacity,ERROR_INSUFFICIENT_BUFFER);
        wcscpy_s(out,capacity,result.c_str());
        return 0;
    } catch (DWORD e) { return e; } catch (...) { return ERROR_GEN_FAILURE; }
}
extern "C" DWORD rhino_elevate(const wchar_t* args) {
    wchar_t exe[32768]{};
    auto count=GetModuleFileName(nullptr,exe,_countof(exe));
    if (!count || count>=_countof(exe)) return ERROR_BAD_PATHNAME;
    SHELLEXECUTEINFO info{};
    info.cbSize=sizeof(info);
    info.fMask=SEE_MASK_NOCLOSEPROCESS|SEE_MASK_NOASYNC;
    info.lpVerb=L"runas";
    info.lpFile=exe;
    info.lpParameters=args;
    info.nShow=SW_HIDE;
    if (!ShellExecuteEx(&info)) return GetLastError();
    DWORD code=ERROR_GEN_FAILURE;
    if (WaitForSingleObject(info.hProcess,INFINITE)==WAIT_OBJECT_0)
        GetExitCodeProcess(info.hProcess,&code);
    CloseHandle(info.hProcess);
    return code;
}
