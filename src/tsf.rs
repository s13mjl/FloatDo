//! 最小 TSF 文本服务：让输入法进入 UI-less 模式，把组合串交给程序内嵌绘制。
//! 只服务任务输入框：文本存储在 TSF 侧是一块临时缓冲区，上屏后同步到输入框。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use windows::core::{implement, Error, Interface, Result, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, E_NOTIMPL, HWND, POINT, RECT, S_OK};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_ThreadMgr, ITextStoreACPSink, ITextStoreACP_Impl, ITfContext,
    ITfContextOwnerCompositionSink, ITfContextOwnerCompositionSink_Impl, ITfContextOwner_Impl,
    ITfDocumentMgr, ITfSource, ITfThreadMgr, TEXT_STORE_LOCK_FLAGS, TS_IAS_QUERYONLY, TS_RT_PLAIN,
    TS_RUNINFO, TS_SELECTIONSTYLE, TS_SELECTION_ACP, TS_STATUS, TS_TEXTCHANGE,
};

#[derive(Default)]
struct Inner {
    /// TSF 侧的文本（组字期间为拼音，上屏后为中文）
    text: Vec<u16>,
    sel_start: i32,
    sel_end: i32,
    composing: bool,
    comp_text: Vec<u16>,
    sink: Option<ITextStoreACPSink>,
}

#[implement(
    windows::Win32::UI::TextServices::ITextStoreACP,
    windows::Win32::UI::TextServices::ITfContextOwner,
    ITfContextOwnerCompositionSink
)]
struct Store {
    hwnd: HWND,
    inner: Mutex<Inner>,
}

fn to_string(v: &[u16]) -> String {
    String::from_utf16_lossy(v)
}

impl ITextStoreACP_Impl for Store_Impl {
    fn AdviseSink(
        &self,
        riid: *const windows::core::GUID,
        punk: Option<&windows::core::IUnknown>,
        _dwmask: u32,
    ) -> Result<()> {
        unsafe {
            if !riid.is_null() && *riid == ITextStoreACPSink::IID {
                if let Some(unk) = punk {
                    self.inner.lock().unwrap_or_else(|e| e.into_inner()).sink = Some(unk.cast()?);
                }
            }
        }
        Ok(())
    }

    fn UnadviseSink(&self, _punk: Option<&windows::core::IUnknown>) -> Result<()> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).sink = None;
        Ok(())
    }

    fn RequestLock(&self, dwlockflags: u32) -> Result<windows::core::HRESULT> {
        let sink = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sink
            .clone();
        if let Some(sink) = sink {
            unsafe {
                sink.OnLockGranted(TEXT_STORE_LOCK_FLAGS(dwlockflags))?;
            }
        }
        Ok(S_OK)
    }

    fn GetStatus(&self) -> Result<TS_STATUS> {
        Ok(TS_STATUS::default())
    }

    fn QueryInsert(
        &self,
        acpteststart: i32,
        acptestend: i32,
        _cch: u32,
        pacpresultstart: *mut i32,
        pacpresultend: *mut i32,
    ) -> Result<()> {
        unsafe {
            if !pacpresultstart.is_null() {
                *pacpresultstart = acpteststart;
            }
            if !pacpresultend.is_null() {
                *pacpresultend = acptestend;
            }
        }
        Ok(())
    }

    fn GetSelection(
        &self,
        _ulindex: u32,
        _ulcount: u32,
        pselection: *mut TS_SELECTION_ACP,
        pcfetched: *mut u32,
    ) -> Result<()> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            if !pselection.is_null() {
                *pselection = TS_SELECTION_ACP {
                    acpStart: inner.sel_start,
                    acpEnd: inner.sel_end,
                    style: TS_SELECTIONSTYLE::default(),
                };
            }
            if !pcfetched.is_null() {
                *pcfetched = 1;
            }
        }
        Ok(())
    }

    fn SetSelection(&self, ulcount: u32, pselection: *const TS_SELECTION_ACP) -> Result<()> {
        if ulcount > 0 && !pselection.is_null() {
            let sel = unsafe { *pselection };
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.sel_start = sel.acpStart;
            inner.sel_end = sel.acpEnd;
        }
        Ok(())
    }

    fn GetText(
        &self,
        acpstart: i32,
        acpend: i32,
        pchplain: PWSTR,
        cchplainreq: u32,
        pcchplainret: *mut u32,
        prgruninfo: *mut TS_RUNINFO,
        cruninforeq: u32,
        pcruninforet: *mut u32,
        pacpnext: *mut i32,
    ) -> Result<()> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let len = inner.text.len() as i32;
        let s = acpstart.clamp(0, len);
        let e = if acpend < 0 {
            len
        } else {
            acpend.clamp(s, len)
        };
        let mut copied = 0usize;
        if !pchplain.0.is_null() && cchplainreq > 0 {
            let count = ((e - s) as usize).min(cchplainreq as usize);
            unsafe {
                std::ptr::copy_nonoverlapping(inner.text[s as usize..].as_ptr(), pchplain.0, count);
            }
            copied = count;
        }
        unsafe {
            if !pcchplainret.is_null() {
                *pcchplainret = copied as u32;
            }
            if !prgruninfo.is_null() && cruninforeq > 0 {
                *prgruninfo = TS_RUNINFO {
                    uCount: copied as u32,
                    r#type: TS_RT_PLAIN,
                };
                if !pcruninforet.is_null() {
                    *pcruninforet = 1;
                }
            }
            if !pacpnext.is_null() {
                *pacpnext = e;
            }
        }
        Ok(())
    }

    fn SetText(
        &self,
        _dwflags: u32,
        acpstart: i32,
        acpend: i32,
        pchtext: &PCWSTR,
        cch: u32,
    ) -> Result<TS_TEXTCHANGE> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let len = inner.text.len() as i32;
        let s = acpstart.clamp(0, len) as usize;
        let e = acpend.clamp(acpstart, len) as usize;
        let text: Vec<u16> =
            unsafe { std::slice::from_raw_parts(pchtext.0, cch as usize) }.to_vec();
        inner.text.splice(s..e, text.iter().copied());
        let new_end = s + text.len();
        inner.sel_start = new_end as i32;
        inner.sel_end = new_end as i32;
        Ok(TS_TEXTCHANGE {
            acpStart: s as i32,
            acpOldEnd: e as i32,
            acpNewEnd: new_end as i32,
        })
    }

    fn GetFormattedText(
        &self,
        _acpstart: i32,
        _acpend: i32,
    ) -> Result<windows::Win32::System::Com::IDataObject> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn GetEmbedded(
        &self,
        _acppos: i32,
        _rguidservice: *const windows::core::GUID,
        _riid: *const windows::core::GUID,
    ) -> Result<windows::core::IUnknown> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn QueryInsertEmbedded(
        &self,
        _pguidservice: *const windows::core::GUID,
        _pformatetc: *const windows::Win32::System::Com::FORMATETC,
    ) -> Result<BOOL> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn InsertEmbedded(
        &self,
        _dwflags: u32,
        _acpstart: i32,
        _acpend: i32,
        _pdataobject: Option<&windows::Win32::System::Com::IDataObject>,
    ) -> Result<TS_TEXTCHANGE> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn InsertTextAtSelection(
        &self,
        dwflags: u32,
        pchtext: &PCWSTR,
        cch: u32,
        pacpstart: *mut i32,
        pacpend: *mut i32,
        pchange: *mut TS_TEXTCHANGE,
    ) -> Result<()> {
        let text: Vec<u16> =
            unsafe { std::slice::from_raw_parts(pchtext.0, cch as usize) }.to_vec();
        let (start, end, _composing, inserted) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let len = inner.text.len() as i32;
            let s = inner.sel_start.clamp(0, len) as usize;
            let e = inner.sel_end.clamp(inner.sel_start, len) as usize;
            if dwflags & TS_IAS_QUERYONLY != 0 {
                (s as i32, e as i32, inner.composing, String::new())
            } else {
                inner.text.splice(s..e, text.iter().copied());
                let new_end = s + text.len();
                inner.sel_start = new_end as i32;
                inner.sel_end = new_end as i32;
                if inner.composing {
                    inner.comp_text = inner.text.clone();
                }
                (s as i32, e as i32, inner.composing, to_string(&text))
            }
        };
        unsafe {
            if !pacpstart.is_null() {
                *pacpstart = start;
            }
            if !pacpend.is_null() {
                *pacpend = end;
            }
            if !pchange.is_null() {
                *pchange = TS_TEXTCHANGE {
                    acpStart: start,
                    acpOldEnd: end,
                    acpNewEnd: start + inserted.encode_utf16().count() as i32,
                };
            }
        }
        Ok(())
    }

    fn InsertEmbeddedAtSelection(
        &self,
        _dwflags: u32,
        _pdataobject: Option<&windows::Win32::System::Com::IDataObject>,
        _pacpstart: *mut i32,
        _pacpend: *mut i32,
        _pchange: *mut TS_TEXTCHANGE,
    ) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn RequestSupportedAttrs(
        &self,
        _dwflags: u32,
        _cfilterattrs: u32,
        _pafilterattrs: *const windows::core::GUID,
    ) -> Result<()> {
        Ok(())
    }

    fn RequestAttrsAtPosition(
        &self,
        _acppos: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const windows::core::GUID,
        _dwflags: u32,
    ) -> Result<()> {
        Ok(())
    }

    fn RequestAttrsTransitioningAtPosition(
        &self,
        _acppos: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const windows::core::GUID,
        _dwflags: u32,
    ) -> Result<()> {
        Ok(())
    }

    fn FindNextAttrTransition(
        &self,
        _acpstart: i32,
        _acphalt: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const windows::core::GUID,
        _dwflags: u32,
        pacpnext: *mut i32,
        pffound: *mut BOOL,
        _plfoundoffset: *mut i32,
    ) -> Result<()> {
        unsafe {
            if !pacpnext.is_null() {
                *pacpnext = 0;
            }
            if !pffound.is_null() {
                *pffound = BOOL(0);
            }
        }
        Ok(())
    }

    fn RetrieveRequestedAttrs(
        &self,
        _ulcount: u32,
        _paattrvals: *mut windows::Win32::UI::TextServices::TS_ATTRVAL,
        pcfetched: *mut u32,
    ) -> Result<()> {
        unsafe {
            if !pcfetched.is_null() {
                *pcfetched = 0;
            }
        }
        Ok(())
    }

    fn GetEndACP(&self) -> Result<i32> {
        Ok(self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .text
            .len() as i32)
    }

    fn GetActiveView(&self) -> Result<u32> {
        Ok(0)
    }

    fn GetACPFromPoint(&self, _vcview: u32, _ptscreen: *const POINT, _dwflags: u32) -> Result<i32> {
        Ok(-1)
    }

    fn GetTextExt(
        &self,
        _vcview: u32,
        _acpstart: i32,
        _acpend: i32,
        prc: *mut RECT,
        _pfclipped: *mut BOOL,
    ) -> Result<()> {
        let rc = crate::taskwin::tsf_caret_rect();
        unsafe {
            if !prc.is_null() {
                *prc = rc;
            }
        }
        Ok(())
    }

    fn GetScreenExt(&self, _vcview: u32) -> Result<RECT> {
        Ok(crate::taskwin::tsf_input_rect())
    }

    fn GetWnd(&self, _vcview: u32) -> Result<HWND> {
        Ok(self.hwnd)
    }
}

impl ITfContextOwner_Impl for Store_Impl {
    fn GetACPFromPoint(&self, _ptscreen: *const POINT, _dwflags: u32) -> Result<i32> {
        Ok(-1)
    }

    fn GetTextExt(
        &self,
        _acpstart: i32,
        _acpend: i32,
        prc: *mut RECT,
        _pfclipped: *mut BOOL,
    ) -> Result<()> {
        let rc = crate::taskwin::tsf_caret_rect();
        unsafe {
            if !prc.is_null() {
                *prc = rc;
            }
        }
        Ok(())
    }

    fn GetScreenExt(&self) -> Result<RECT> {
        Ok(crate::taskwin::tsf_input_rect())
    }

    fn GetStatus(&self) -> Result<TS_STATUS> {
        Ok(TS_STATUS::default())
    }

    fn GetWnd(&self) -> Result<HWND> {
        Ok(self.hwnd)
    }

    fn GetAttribute(
        &self,
        _rguidattribute: *const windows::core::GUID,
    ) -> Result<windows::core::VARIANT> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
}

impl ITfContextOwnerCompositionSink_Impl for Store_Impl {
    fn OnStartComposition(
        &self,
        _pcomposition: Option<&windows::Win32::UI::TextServices::ITfCompositionView>,
    ) -> Result<BOOL> {
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.composing = true;
            inner.text.clear();
            inner.sel_start = 0;
            inner.sel_end = 0;
            inner.comp_text.clear();
        }
        crate::taskwin::tsf_begin_composition();
        crate::taskwin::ime_log!("TSF start composition");
        // TRUE 表示组合串由应用程序显示，输入法不再自己画
        Ok(BOOL(1))
    }

    fn OnUpdateComposition(
        &self,
        _pcomposition: Option<&windows::Win32::UI::TextServices::ITfCompositionView>,
        _prangenew: Option<&windows::Win32::UI::TextServices::ITfRange>,
    ) -> Result<()> {
        let text = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            to_string(&inner.text)
        };
        crate::taskwin::tsf_update_composition(text.clone());
        crate::taskwin::ime_log!("TSF update comp_len={}", text.chars().count());
        Ok(())
    }

    fn OnEndComposition(
        &self,
        _pcomposition: Option<&windows::Win32::UI::TextServices::ITfCompositionView>,
    ) -> Result<()> {
        let (final_text, pinyin) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.composing = false;
            let t = to_string(&inner.text);
            let p = to_string(&inner.comp_text);
            inner.text.clear();
            inner.comp_text.clear();
            inner.sel_start = 0;
            inner.sel_end = 0;
            (t, p)
        };
        // 与组字串不同才视为真正上屏（取消组字时文本仍是拼音）
        let committed = if !final_text.is_empty() && final_text != pinyin {
            Some(final_text.clone())
        } else {
            None
        };
        crate::taskwin::ime_log!(
            "TSF end final_len={} pinyin_len={} committed={}",
            final_text.chars().count(),
            pinyin.chars().count(),
            committed.is_some()
        );
        crate::taskwin::tsf_end_composition(committed);
        Ok(())
    }
}

struct Handles {
    thread_mgr: ITfThreadMgr,
    doc: ITfDocumentMgr,
    _ctx: ITfContext,
    _store: windows::core::IUnknown,
    _source: ITfSource,
}

// TSF 只在创建窗口的 UI 线程（STA）上访问，这里只是让静态变量能存放接口指针。
unsafe impl Send for Handles {}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static HANDLES: Mutex<Option<Handles>> = Mutex::new(None);

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// 初始化 TSF 并让当前窗口成为 TSF 焦点；失败时保持 IMM 路径。
pub unsafe fn init(hwnd: HWND) -> bool {
    let result = (|| -> Result<Handles> {
        let _hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        crate::taskwin::ime_log!("TSF step coinit hr={:?}", _hr);
        let thread_mgr: ITfThreadMgr =
            CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
        crate::taskwin::ime_log!("TSF step thread_mgr");
        let client_id = thread_mgr.Activate()?;
        crate::taskwin::ime_log!("TSF step activate");
        let doc = thread_mgr.CreateDocumentMgr()?;
        crate::taskwin::ime_log!("TSF step docmgr");
        let store = Store {
            hwnd,
            inner: Mutex::new(Inner::default()),
        };
        let unknown: windows::core::IUnknown = store.into();
        let mut ctx: Option<ITfContext> = None;
        let mut cookie = 0u32;
        doc.CreateContext(client_id, 0, Some(&unknown), &mut ctx, &mut cookie)?;
        crate::taskwin::ime_log!("TSF step context");
        let ctx = ctx.ok_or_else(|| Error::from_hresult(E_NOTIMPL))?;
        doc.Push(Some(&ctx))?;
        crate::taskwin::ime_log!("TSF step push");
        thread_mgr.SetFocus(Some(&doc))?;
        crate::taskwin::ime_log!("TSF step focus");
        let source: ITfSource = ctx.cast()?;
        crate::taskwin::ime_log!("TSF step source");
        let sink: ITfContextOwnerCompositionSink = unknown.cast()?;
        let sink_unknown: windows::core::IUnknown = sink.cast()?;
        let _ = source.AdviseSink(&ITfContextOwnerCompositionSink::IID, &sink_unknown);
        Ok(Handles {
            thread_mgr,
            doc,
            _ctx: ctx,
            _store: unknown,
            _source: source,
        })
    })();
    match result {
        Ok(h) => {
            *HANDLES.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
            ACTIVE.store(true, Ordering::Relaxed);
            crate::taskwin::ime_log!("TSF init ok");
            true
        }
        Err(_e) => {
            crate::taskwin::ime_log!("TSF init failed: {}", _e);
            false
        }
    }
}

/// 窗口获得 / 失去焦点时同步 TSF 焦点。
pub fn set_focus(active: bool) {
    if let Some(h) = HANDLES.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        unsafe {
            let _ = if active {
                h.thread_mgr.SetFocus(Some(&h.doc))
            } else {
                h.thread_mgr.SetFocus(None)
            };
        }
    }
}
