//! Listen to the RDP control: why it disconnected, and where Windows' question for the password
//! stands. The control offers no property for either. It says only that its window came and went,
//! never what somebody typed.
use super::*;
use std::{cell::RefCell, rc::Rc};
use windows::{
    Win32::{
        Foundation::E_NOTIMPL,
        System::Com::{
            EXCEPINFO, IConnectionPoint, IConnectionPointContainer, IDispatch_Impl, IDispatch_Vtbl,
            ITypeInfo,
        },
    },
    core::implement,
};

/// `IMsTscAxEvents`, a dispatch-only interface:
/// <https://learn.microsoft.com/windows/win32/termserv/imstscaxevents-interface>.
#[interface("336D5562-EFA8-482E-8CB3-C5C0FC7A7DB6")]
unsafe trait IMsTscAxEvents: IDispatch {}

/// `OnDisconnected(long discReason)`.
const ON_DISCONNECTED: i32 = 4;
/// `OnAuthenticationWarningDisplayed()`, before Windows asks for the password. It is raised again
/// when the password before was not the right one.
const ON_QUESTION: i32 = 18;
/// `OnAuthenticationWarningDismissed()`.
const ON_ANSWER: i32 = 19;

type Tell = Arc<dyn Fn(Asking) + Send + Sync>;

#[derive(Default)]
struct Question {
    /// The last word of the control, and when it came.
    heard: Cell<Option<(Asking, Instant)>>,
    asked_before: Cell<bool>,
    tell: RefCell<Option<Tell>>,
}

impl Question {
    fn now(&self, asking: Asking) {
        self.heard.set(Some((asking, Instant::now())));
        if let Some(tell) = &*self.tell.borrow() {
            tell(asking);
        }
    }
}

#[implement(IMsTscAxEvents)]
struct Sink(Arc<OnceLock<i32>>, Rc<Question>);

impl IMsTscAxEvents_Impl for Sink_Impl {}

impl IDispatch_Impl for Sink_Impl {
    fn GetTypeInfoCount(&self) -> windows::core::Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> windows::core::Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }
    fn GetIDsOfNames(
        &self,
        _: *const GUID,
        _: *const PCWSTR,
        _: u32,
        _: u32,
        _: *mut i32,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Invoke(
        &self,
        id: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        parameters: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> windows::core::Result<()> {
        match id {
            ON_DISCONNECTED => {}
            ON_QUESTION if self.1.asked_before.replace(true) => {
                self.1.now(Asking::Again);
                return Ok(());
            }
            ON_QUESTION => {
                self.1.now(Asking::Windows);
                return Ok(());
            }
            ON_ANSWER => {
                self.1.now(Asking::SigningIn);
                return Ok(());
            }
            _ => return Ok(()),
        }
        // SAFETY: the control keeps its parameters live for this call. The
        // first argument is read only if one exists and is tagged VT_I4.
        unsafe {
            if let Some(parameters) = parameters.as_ref()
                && parameters.cArgs == 1
                && let Some(value) = parameters.rgvarg.as_ref()
                && value.Anonymous.Anonymous.vt == VT_I4
            {
                let _ = self.0.set(value.Anonymous.Anonymous.Anonymous.lVal);
            }
        }
        Ok(())
    }
}

pub(super) struct Events {
    point: IConnectionPoint,
    cookie: u32,
    reason: Arc<OnceLock<i32>>,
    question: Rc<Question>,
}

impl Events {
    pub(super) fn listen(control: &IDispatch) -> Result<Self> {
        let reason = Arc::new(OnceLock::new());
        let question = Rc::new(Question::default());
        let sink: IMsTscAxEvents = Sink(Arc::clone(&reason), Rc::clone(&question)).into();
        let sink: IUnknown = sink.cast()?;
        let container: IConnectionPointContainer = control.cast()?;
        // SAFETY: the control and sink are live on this STA. The connection
        // point holds its own sink reference until `Unadvise`.
        unsafe {
            let point = container.FindConnectionPoint(&IMsTscAxEvents::IID)?;
            let cookie = point.Advise(&sink)?;
            Ok(Self {
                point,
                cookie,
                reason,
                question,
            })
        }
    }

    pub(super) fn disconnected(&self) -> Option<i32> {
        self.reason.get().copied()
    }

    /// Where the question stands, and since when. Nothing before Windows asks.
    pub(super) fn heard(&self) -> Option<(Asking, Instant)> {
        self.question.heard.get()
    }

    pub(super) fn tell(&self, tell: Tell) {
        *self.question.tell.borrow_mut() = Some(tell);
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        // SAFETY: the cookie came from this connection point and is used once.
        let _ = unsafe { self.point.Unadvise(self.cookie) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_disconnect_event_sets_the_reason_once() {
        let reason = Arc::new(OnceLock::new());
        let sink: IMsTscAxEvents = Sink(Arc::clone(&reason), Rc::default()).into();
        let sink: IDispatch = sink.cast().unwrap();
        let raise = |id: i32, value: &Variant| {
            let parameters = DISPPARAMS {
                rgvarg: (&value.0 as *const VARIANT).cast_mut(),
                cArgs: 1,
                ..Default::default()
            };
            // SAFETY: the parameters point at live locals for the whole call.
            unsafe {
                sink.Invoke(
                    id,
                    &GUID::zeroed(),
                    0,
                    DISPATCH_METHOD,
                    &parameters,
                    None,
                    None,
                    None,
                )
            }
            .unwrap();
        };
        raise(22, &Variant::int(-5));
        raise(ON_DISCONNECTED, &Variant::text("2055"));
        assert_eq!(reason.get(), None);
        raise(ON_DISCONNECTED, &Variant::int(2055));
        raise(ON_DISCONNECTED, &Variant::int(1));
        assert_eq!(reason.get(), Some(&2055));
    }
    #[test]
    fn a_window_that_comes_a_second_time_asks_for_another_password() {
        use std::sync::Mutex;
        let question = Rc::new(Question::default());
        let sink: IMsTscAxEvents = Sink(Arc::default(), Rc::clone(&question)).into();
        let sink: IDispatch = sink.cast().unwrap();
        let told = Arc::new(Mutex::new(Vec::new()));
        let tells = Arc::clone(&told);
        *question.tell.borrow_mut() = Some(Arc::new(move |asking| {
            tells.lock().unwrap().push(asking);
        }));
        assert!(question.heard.get().is_none());
        // 2 is OnConnected, which says nothing about the question.
        for id in [ON_QUESTION, ON_ANSWER, ON_QUESTION, ON_ANSWER, 2] {
            let none = DISPPARAMS::default();
            // SAFETY: the parameters point at live locals for the whole call.
            unsafe {
                sink.Invoke(
                    id,
                    &GUID::zeroed(),
                    0,
                    DISPATCH_METHOD,
                    &none,
                    None,
                    None,
                    None,
                )
            }
            .unwrap();
        }
        use Asking::*;
        assert_eq!(
            *told.lock().unwrap(),
            [Windows, SigningIn, Again, SigningIn]
        );
        assert_eq!(question.heard.get().unwrap().0, SigningIn);
    }
}
