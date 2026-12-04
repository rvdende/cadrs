//! The MCP server (Model Context Protocol): AI assistants (Claude Desktop, Claude Code, Cursor,
//! …) drive the running app through it, as the Preferences' **Enable MCP server** turns it on.
//!
//! - It serves Streamable HTTP on a loopback address (`http://127.0.0.1:<port>/mcp`) from a
//!   thread of its own with its own tokio runtime, so the app needs neither.
//! - Each tool call becomes a [`Request`] holding a typed [`Call`]. The app takes the requests
//!   off [`Server::try_next`] on its main thread, runs them through its command layer (so they
//!   are undoable like any edit) and answers with [`Request::reply`]: a JSON value, or an error
//!   the assistant reads; [`Request::reply_image`] answers with a PNG (a screenshot) the
//!   assistant sees.
//! - The tools' parameters are the structs in [`tools`]; their JSON schemas (from their doc
//!   comments) are what the assistant sees.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::transport::StreamableHttpServerConfig;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::tower::StreamableHttpService;
use rmcp::{ErrorData, ServerHandler, tool, tool_handler, tool_router};
use tokio_util::sync::CancellationToken;

pub mod tools;

use tools::*;

/// The default port (`http://127.0.0.1:7680/mcp`).
pub const DEFAULT_PORT: u16 = 7680;

/// How long a call may wait for the app (a rebuild included) before the assistant is told so.
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// What the assistant asked for.
#[derive(Debug, Clone)]
pub enum Call {
    CreateDocument(CreateDocument),
    OpenDocument(OpenDocument),
    GetDocument,
    GetFrameStats(GetFrameStats),
    Rebuild(Rebuild),
    GetVariables(GetVariables),
    SetVariable(SetVariable),
    DeleteVariable(DeleteVariable),
    AddVariableStudio(AddPartStudio),
    SetThreadsCosmetic(SetThreadsCosmetic),
    ListFeatureTypes(ListFeatureTypes),
    AddPartStudio(AddPartStudio),
    AddAssembly(AddPartStudio),
    AddSketch(AddSketch),
    Extrude(Extrude),
    Screenshot(Screenshot),
    AddFeature(AddFeature),
    EditFeature(EditFeature),
    EditSketch(EditSketch),
    GetFeature(FeatureName),
    DeleteFeature(FeatureName),
    RenameFeature(RenameFeature),
    SetPart(SetPart),
    SetFeatureVisible(SetFeatureVisible),
    SetRollback(SetRollback),
    ShowFeature(FeatureName),
    GetUiLayout(GetUiLayout),
    SetPreferences(SetPreferences),
    ListFaces(PartStudio),
    ListEdges(PartStudio),
    ListVertices(PartStudio),
    GetSelection,
    Undo,
    CreateVersion(CreateVersion),
    ListVersions,
    RestoreVersion(VersionName),
    ImportStep(ImportStep),
    ImportSolidWorks(ImportSolidWorks),
    ExportStep(ExportStep),
    ExportFile(ExportFile),
    RunScenario(RunScenario),
    CreateDrawing(CreateDrawing),
    AddAnnotation(AddAnnotation),
    AddView(AddView),
    EditView(EditView),
    AddSectionView(AddSectionView),
    AddNote(AddNote),
    ShowSection(ShowSection),
    RenameTab(RenameTab),
    DeleteTab(TabName),
    OpenTab(TabName),
    GetAssembly(AssemblyName),
    InsertInstance(InsertInstance),
    GetNodeGraph(PartStudio),
    ConnectParameter(ConnectParameter),
    ImportFile(ImportFile),
    AddMate(AddMate),
    SetMateValues(SetMateValues),
    MoveInstance(MoveInstance),
    DragPart(DragPart),
    DeleteInstances(DeleteInstances),
    SetInstances(SetInstances),
    DeleteMates(DeleteMates),
    SetMate(SetMate),
    GetMachine(AssemblyName),
    SetMachine(SetMachine),
    JogMachine(JogMachine),
    GetCam(GetCam),
    SetCamMachine(SetCamMachine),
    GetBoard(BoardName),
    GetBoardFit(BoardFit),
    DeriveBoard(DeriveBoard),
    CreateBoardFromSketch(CreateBoardFromSketch),
    MoveFootprint(MoveFootprint),
    AddFootprint(AddFootprint),
    RemoveFootprint(RemoveFootprint),
    LinkOutline(LinkOutline),
    GetConfiguration(GetConfiguration),
    SetConfiguration(SetConfiguration),
    SetActiveConfiguration(SetActiveConfiguration),
    SetInstanceConfiguration(SetInstanceConfiguration),
}

/// What the app answers.
#[derive(Debug, Clone)]
enum Answer {
    Json(serde_json::Value),
    /// A PNG, with a line about it.
    Image {
        png: Vec<u8>,
        caption: String,
    },
}

/// A tool call waiting for the app.
pub struct Request {
    pub call: Call,
    reply: tokio::sync::oneshot::Sender<Result<Answer, String>>,
}

impl Request {
    /// Answers the call: what it did, or why it failed.
    pub fn reply(self, result: Result<serde_json::Value, String>) {
        let _ = self.reply.send(result.map(Answer::Json));
    }

    /// Answers with a PNG image (and a caption).
    pub fn reply_image(self, png: Vec<u8>, caption: String) {
        let _ = self.reply.send(Ok(Answer::Image { png, caption }));
    }
}

/// Who may call the server. The server has no password: this is what stands between it and
/// whoever can reach its port.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Access {
    /// Programs on this computer only. A request a web page of another site sent, or one that
    /// names the computer by a made-up host name, is refused.
    #[default]
    Local,
    /// This computer and these addresses.
    Allowed(Vec<IpAddr>),
    /// Anyone who can reach the port: nothing is checked.
    Open,
}

/// An address as itself: an IPv4 one written as IPv6 (`::ffff:10.0.0.5`, as a socket bound to
/// every address reports its IPv4 callers) is the IPv4 one.
fn plain(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    }
}

/// The host of a `Host` header (`127.0.0.1:7680`, `[::1]:7680`, `localhost`) or of an `Origin`
/// (`http://localhost:5173`): without the scheme and the port.
fn host_of(text: &str) -> &str {
    let rest = text.split_once("://").map_or(text, |(_, r)| r);
    let rest = rest.split('/').next().unwrap_or(rest);
    if let Some(v6) = rest.strip_prefix('[') {
        return v6.split(']').next().unwrap_or(v6);
    }
    // (A bare IPv6 address has several colons, and no port to cut.)
    match rest.rsplit_once(':') {
        Some((host, _)) if !host.contains(':') => host,
        _ => rest,
    }
}

impl Access {
    /// The address the server listens on for a port: this computer's own alone for
    /// [`Access::Local`], every network address otherwise.
    pub fn listen_on(&self, port: u16) -> SocketAddr {
        match self {
            Access::Local => SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port)),
            _ => SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, port)),
        }
    }

    fn lets_in(&self, ip: IpAddr) -> bool {
        let ip = plain(ip);
        ip.is_loopback()
            || match self {
                Access::Local => false,
                Access::Allowed(list) => list.iter().any(|a| plain(*a) == ip),
                Access::Open => true,
            }
    }

    /// Whether a request may be answered: from `peer`, with these `Host` and `Origin` headers.
    /// Says why not.
    ///
    /// - The caller's address must be let in.
    /// - `Host` must name this computer by an address that is let in, or by `localhost`: a web
    ///   page that reaches the server through a host name of its own (DNS rebinding) sends that
    ///   name.
    /// - `Origin`, which a browser adds to a page's request, must be of a host that is let in:
    ///   a page of another site is refused. (A program that is no browser sends none.)
    pub fn permits(
        &self,
        peer: IpAddr,
        host: Option<&str>,
        origin: Option<&str>,
    ) -> Result<(), &'static str> {
        if *self == Access::Open {
            return Ok(());
        }
        if !self.lets_in(peer) {
            return Err("this address may not use cadrs's MCP server");
        }
        let known = |text: &str| {
            let host = host_of(text);
            host.eq_ignore_ascii_case("localhost")
                || host.parse::<IpAddr>().is_ok_and(|ip| match self {
                    // (Bound to every address, the server is reached by the computer's own
                    // address on the network: any address will do, a name will not.)
                    Access::Allowed(_) => true,
                    _ => self.lets_in(ip),
                })
        };
        if !host.is_some_and(known) {
            return Err("the request's Host is not this computer's address");
        }
        match origin {
            Some(o)
                if !host_of(o).eq_ignore_ascii_case("localhost")
                    && !host_of(o)
                        .parse::<IpAddr>()
                        .is_ok_and(|ip| self.lets_in(ip)) =>
            {
                Err("a page of another site may not use cadrs's MCP server")
            }
            _ => Ok(()),
        }
    }
}

/// Refuses the requests [`Access::permits`] doesn't let through, with 403 and why.
async fn guard(
    access: std::sync::Arc<Access>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    // (Worked out before the request is passed on: nothing borrowed from it is held meanwhile.)
    let allowed = {
        let header =
            |name: axum::http::HeaderName| req.headers().get(name).and_then(|v| v.to_str().ok());
        match req
            .extensions()
            .get::<axum::extract::ConnectInfo<SocketAddr>>()
        {
            Some(peer) => access.permits(
                peer.0.ip(),
                header(axum::http::header::HOST),
                header(axum::http::header::ORIGIN),
            ),
            None => Err("the caller's address is unknown"),
        }
    };
    match allowed {
        Ok(()) => next.run(req).await,
        Err(why) => (axum::http::StatusCode::FORBIDDEN, why).into_response(),
    }
}

/// The running server. Dropping it stops it.
pub struct Server {
    addr: SocketAddr,
    requests: Mutex<mpsc::Receiver<Request>>,
    cancel: CancellationToken,
}

impl Server {
    /// Starts serving on `addr` ([`Access::listen_on`]'s for a port), for the callers `access`
    /// lets in. Fails if the port can't be bound.
    pub fn start(addr: SocketAddr, access: Access) -> io::Result<Server> {
        let access = std::sync::Arc::new(access);
        let listener = std::net::TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let (tx, rx) = mpsc::channel();
        let cancel = CancellationToken::new();
        let ct = cancel.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("cadrs-mcp".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => l,
                        Err(e) => {
                            eprintln!("cadrs mcp: {e}");
                            return;
                        }
                    };
                    let service: StreamableHttpService<Cadrs, LocalSessionManager> =
                        StreamableHttpService::new(
                            move || Ok(Cadrs::new(tx.clone())),
                            Default::default(),
                            StreamableHttpServerConfig::default()
                                .with_sse_keep_alive(None)
                                .with_cancellation_token(ct.child_token()),
                        );
                    let router = axum::Router::new().nest_service("/mcp", service).layer(
                        axum::middleware::from_fn(
                            move |req: axum::extract::Request, next: axum::middleware::Next| {
                                guard(access.clone(), req, next)
                            },
                        ),
                    );
                    let _ = axum::serve(
                        listener,
                        router.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(async move { ct.cancelled_owned().await })
                    .await;
                });
            })?;
        Ok(Server {
            addr,
            requests: Mutex::new(rx),
            cancel,
        })
    }

    /// Where clients connect: `http://127.0.0.1:7680/mcp`.
    pub fn url(&self) -> String {
        url(self.addr)
    }

    /// The next call waiting for the app, if any.
    pub fn try_next(&self) -> Option<Request> {
        self.requests.lock().ok()?.try_recv().ok()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The endpoint's URL for an address (this computer's own, for a server on every address).
pub fn url(addr: SocketAddr) -> String {
    let addr = if addr.ip().is_unspecified() {
        SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, addr.port()))
    } else {
        addr
    };
    format!("http://{addr}/mcp")
}

/// The tools: each sends its call to the app and waits for the answer.
#[derive(Clone)]
struct Cadrs {
    tx: mpsc::Sender<Request>,
    tool_router: ToolRouter<Self>,
}

impl Cadrs {
    fn new(tx: mpsc::Sender<Request>) -> Self {
        Self {
            tx,
            tool_router: Self::tool_router(),
        }
    }

    async fn call(&self, call: Call) -> Result<CallToolResult, ErrorData> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        if self.tx.send(Request { call, reply }).is_err() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "cadrs is shutting down",
            )]));
        }
        Ok(match tokio::time::timeout(CALL_TIMEOUT, answer).await {
            Ok(Ok(Ok(Answer::Json(v)))) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&v).unwrap_or_default(),
            )]),
            Ok(Ok(Ok(Answer::Image { png, caption }))) => {
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD.encode(png);
                CallToolResult::success(vec![
                    ContentBlock::image(data, "image/png"),
                    ContentBlock::text(caption),
                ])
            }
            Ok(Ok(Err(e))) => CallToolResult::error(vec![ContentBlock::text(e)]),
            Ok(Err(_)) => CallToolResult::error(vec![ContentBlock::text("cadrs dropped the call")]),
            Err(_) => {
                CallToolResult::error(vec![ContentBlock::text("cadrs did not answer in time")])
            }
        })
    }
}

#[tool_router]
impl Cadrs {
    #[tool(
        description = "Create a new cadrs document and open it in the app. It starts with a Part Studio \
        (\"Part Studio 1\", the active tab) and an Assembly. Any open document is saved first."
    )]
    async fn create_document(
        &self,
        Parameters(p): Parameters<CreateDocument>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::CreateDocument(p)).await
    }

    #[tool(
        description = "Open a stored document by its name or id (any open document is saved first)."
    )]
    async fn open_document(
        &self,
        Parameters(p): Parameters<OpenDocument>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::OpenDocument(p)).await
    }

    #[tool(
        description = "Describe the open document: its tabs, and for the active Part Studio its features \
        (with any rebuild errors) and parts (volume in mm³, bounding box in mm)."
    )]
    async fn get_document(&self) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetDocument).await
    }

    #[tool(
        description = "The app's frame rate over the last two seconds: fps, the number of frames, and \
        frame times in ms (mean, median, 95th percentile, max); and where the last second's frames went \
        (profile): CPU ms a frame of the main loop's schedules, the slowest schedules and systems (with \
        their most in one frame and runs a frame), and the GPU ms of the slowest render passes. The CPU \
        times are only there when cadrs started with them on (profile.cpu.timed; they slow it down): \
        the Time systems preference, or CADRS_FRAME_PROFILE=1. The panel at the bottom left of the 3D \
        view shows the same when the frame_stats preference asks for it (set_preferences)."
    )]
    async fn get_frame_stats(
        &self,
        Parameters(p): Parameters<GetFrameStats>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetFrameStats(p)).await
    }

    #[tool(
        description = "Rebuild a Part Studio of the open document from scratch, as the app menu's Full rebuild \
        does (the rebuild cache is emptied first, so every feature is computed again), and report how long \
        it took: the whole rebuild and each part feature, in ms. Use it to measure what a change costs."
    )]
    async fn rebuild(
        &self,
        Parameters(p): Parameters<Rebuild>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::Rebuild(p)).await
    }

    #[tool(
        description = "Create a drawing of a Part Studio and open it as a tab: its front, top, side and \
        isometric views (four_views) on a sheet, at the largest scale that fits or at the given scale. Returns \
        the drawing's name and its views (names, ids, anchors and frames) for add_annotation."
    )]
    async fn create_drawing(
        &self,
        Parameters(p): Parameters<CreateDrawing>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::CreateDrawing(p)).await
    }

    #[tool(
        description = "Add an annotation to a drawing view: a dimension (Diameter, Radius, Distance or Angle, \
        between edges or points of the part), in the view's 2D coordinates (mm). Returns the annotation's id."
    )]
    async fn add_annotation(
        &self,
        Parameters(p): Parameters<AddAnnotation>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddAnnotation(p)).await
    }

    #[tool(
        description = "Add a view of the Part Studio to a drawing's sheet, seen along any direction (dir: eye into the \
        model; x: the model direction pointing right on the sheet) with the model origin at `anchor` (sheet mm from the \
        bottom-left corner), optionally with hidden lines, shading, its own scale and a turn on the sheet. \
        create_drawing with four_views false gives an empty sheet to lay out. Returns the view."
    )]
    async fn add_view(
        &self,
        Parameters(p): Parameters<AddView>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddView(p)).await
    }

    #[tool(
        description = "Change a view of a drawing: move it (anchor), rename it, set its scale, hidden lines, shading \
        or turn, free it from its parent's alignment, or delete it. Returns the drawing's views."
    )]
    async fn edit_view(
        &self,
        Parameters(p): Parameters<EditView>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::EditView(p)).await
    }

    #[tool(
        description = "Add a section view of a drawing view, cut along the line a-b (the cut view's 2D model mm) and \
        folded out towards the sheet point `at`: the material between the eye and the cutting plane is removed and \
        the cut faces are hatched; the cutting line with its letter is drawn on the parent. Returns the view."
    )]
    async fn add_section_view(
        &self,
        Parameters(p): Parameters<AddSectionView>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddSectionView(p)).await
    }

    #[tool(
        description = "Add a text note to a drawing's sheet (technical requirements, a view's title), its top-left \
        corner at `at` in sheet mm."
    )]
    async fn add_note(
        &self,
        Parameters(p): Parameters<AddNote>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddNote(p)).await
    }

    #[tool(
        description = "Show a drawing's section view in the Part Studio it cuts: switches to the Part Studio, cuts \
        the 3D view by the section's plane (the Section view cutaway) and looks at the cut as the drawing does. \
        Without a name: lists the document's drawing sections (name, drawing, Part Studio, plane)."
    )]
    async fn show_section(
        &self,
        Parameters(p): Parameters<ShowSection>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ShowSection(p)).await
    }

    #[tool(
        description = "A Part Studio's node graph (the node view of its feature list): each node (one per \
        feature, the Configuration node, the Parts node) with its type, place, input fields and their \
        expressions, suppression and its UI name (for get_ui_layout and run_scenario while the node view is \
        open), and every wire (from node and socket to node and socket; geometry, value or bypass), as the \
        node view draws them. Works with the node view closed too."
    )]
    async fn get_node_graph(
        &self,
        Parameters(p): Parameters<PartStudio>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetNodeGraph(p)).await
    }

    #[tool(
        description = "Wire a feature's field (\"Depth\") or its Bypass (suppression) to an expression of the \
        configuration's inputs (\"#length\"), as the node view's wires do; without expr, unwire it. Returns the \
        configuration and the parts."
    )]
    async fn connect_parameter(
        &self,
        Parameters(p): Parameters<ConnectParameter>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ConnectParameter(p)).await
    }

    #[tool(
        description = "Rename a tab: a Part Studio (the title block of its drawings shows the name) or a drawing."
    )]
    async fn rename_tab(
        &self,
        Parameters(p): Parameters<RenameTab>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::RenameTab(p)).await
    }

    #[tool(
        description = "Make a tab of the open document (a Part Studio, Assembly, drawing, …) the active one, \
        as clicking it in the tab bar does: the 3D view and screenshots show it."
    )]
    async fn open_tab(
        &self,
        Parameters(p): Parameters<TabName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::OpenTab(p)).await
    }

    #[tool(
        description = "Delete a tab. A Part Studio or Assembly that an assembly still has instances of \
        is refused (delete those instances first)."
    )]
    async fn delete_tab(
        &self,
        Parameters(p): Parameters<TabName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::DeleteTab(p)).await
    }

    #[tool(
        description = "Describe an Assembly tab: its instances (name, id, source tab and part, position \
        in mm, fixed, hidden, suppressed) and its mate features, each with its position, its two connectors (a and b: the instance \
        and, for a connector at a frame, its origin and axes in the instance's own coordinates) and its limits; \
        a mate that doesn't hold where the parts are (it can't hold with the others) has misses_mm, how far off it is."
    )]
    async fn get_assembly(
        &self,
        Parameters(p): Parameters<AssemblyName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetAssembly(p)).await
    }

    #[tool(
        description = "Insert into an assembly a whole Part Studio (one rigid instance of all its parts), \
        one of its parts (by the name its Parts list shows, or its first name, \"Part 1\"), or another Assembly (a subassembly), at a position (mm; omitted: the origin, so the parts sit where they are in their \
        Part Studio), optionally fixed; or one on each point of a sketch (on_sketch_points: a sketch of points, patterned \
        in the sketch for a grid or a ring). One undo step. Returns the assembly as get_assembly does \
        (on sketch points: how many were inserted and the assembly's instance count)."
    )]
    async fn insert_instance(
        &self,
        Parameters(p): Parameters<InsertInstance>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::InsertInstance(p)).await
    }

    #[tool(
        description = "Import a file (STEP, IGES, BREP, Parasolid, SolidWorks, STL or GLB) into the open document as a new Part \
        Studio tab holding an Import feature, and make it the active tab. units sets what a mesh's numbers \
        are (\"m\" for an STL in metres; a GLB is in metres unless told); y_axis_up turns a Y-up file \
        Z-up (a GLB always is). One undo step. A cadrs document (.cadrs) is instead copied into the \
        library and opened, the open document saved first."
    )]
    async fn import_file(
        &self,
        Parameters(p): Parameters<ImportFile>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ImportFile(p)).await
    }

    #[tool(
        description = "Add a mate (Fastened, Revolute, Slider, Cylindrical, Planar, Ball or Parallel) between \
        two instances of an assembly, each connector a frame in its instance's own coordinates (origin in mm, \
        Z and X axes), optionally with limits. The solver then places the instances so the mate holds (the \
        second connector's instance moves unless it is fixed). When the mates can't all hold, the Mate \
        Features list's order is their priority: the mates that can't hold with those before them \
        (the new one, last) break and the rest hold (solved: false, broken: their names; misses_mm in \
        each mate: how far off it is). One undo step. Returns the assembly as get_assembly does, with each mate's current position."
    )]
    async fn add_mate(
        &self,
        Parameters(p): Parameters<AddMate>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddMate(p)).await
    }

    #[tool(
        description = "Drive mates of an assembly to positions (degrees for a revolute's angle, mm for a \
        slider) and solve: the instances move so every mate holds, as Animate or a named position moves \
        them; mates not named stay at their positions where they can (when they share a motion with a \
        named one, as a Planar and a Cylindrical on the same link do, they follow it), and a value past \
        a mate's limits is held at the limit (listed in held_at_limit). Nothing moves when the mates \
        can't all hold (solved: false). One undo step. Returns the assembly as get_assembly does: each instance's placement \
        (translation_mm and rotation rows) and each mate's position."
    )]
    async fn set_mate_values(
        &self,
        Parameters(p): Parameters<SetMateValues>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetMateValues(p)).await
    }

    #[tool(
        description = "Place an instance of an assembly: its origin's position (mm) and its orientation (a \
        turn about an axis from its Part Studio's own), or with relative both from where it is. The mates \
        are not solved, so the instance goes exactly there: a mate that no longer holds has misses_mm in \
        the reply (set_mate moves its connector). One undo step. Returns the assembly as get_assembly does."
    )]
    async fn move_instance(
        &self,
        Parameters(p): Parameters<MoveInstance>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::MoveInstance(p)).await
    }

    #[tool(
        description = "Drag a part of an assembly as the pointer does in the 3D view: a point of it (its \
        origin unless grab is given) pulled in steps along a line to `to`, under the mates and limits, then \
        let go. A part inside a rigid subassembly poses it (the subassembly is made flexible, its base \
        stays). One undo step. The assembly's tab must be the active one (open_tab). Returns each step's \
        reach (where the point got to, how far from where it was pulled, how far what is held still \
        moved) and release_jump_mm, how far letting go moved a part from where the last step drew it."
    )]
    async fn drag_part(
        &self,
        Parameters(p): Parameters<DragPart>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::DragPart(p)).await
    }

    #[tool(
        description = "Delete instances of an assembly, with the mates that need them. One undo step. \
        Returns the assembly as get_assembly does."
    )]
    async fn delete_instances(
        &self,
        Parameters(p): Parameters<DeleteInstances>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::DeleteInstances(p)).await
    }

    #[tool(
        description = "Fix or free instances of an assembly (fixed: the solver keeps them put), and hide or \
        show them. One undo step. Returns the assembly as get_assembly does."
    )]
    async fn set_instances(
        &self,
        Parameters(p): Parameters<SetInstances>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetInstances(p)).await
    }

    #[tool(
        description = "Delete mate features of an assembly, by name. The instances stay where they are. One \
        undo step. Returns the assembly as get_assembly does."
    )]
    async fn delete_mates(
        &self,
        Parameters(p): Parameters<DeleteMates>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::DeleteMates(p)).await
    }

    #[tool(
        description = "Change a mate of an assembly: rename it, suppress or unsuppress it, replace a \
        connector with a frame in its instance's own coordinates (as add_mate's), set or remove its limits. \
        The assembly is then solved, as after add_mate (solved, broken). One undo step. Returns the \
        assembly as get_assembly does."
    )]
    async fn set_mate(
        &self,
        Parameters(p): Parameters<SetMate>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetMate(p)).await
    }

    #[tool(
        description = "Describe an assembly as a machine (a CNC mill or robot modelled with mates): its two \
        mounts (where the tool and the work go on), the axes its mates make between them (name, mate, side, \
        linear or rotary, current value, home, travel), its actuators, the free mates that could be actuators, \
        the tool change, the controller, where the tool mount is over the table mount (tool_in_table) and the \
        issues that keep it from being a machine. Works on an assembly that is not set up yet too (set_up false)."
    )]
    async fn get_machine(
        &self,
        Parameters(p): Parameters<AssemblyName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetMachine(p)).await
    }

    #[tool(
        description = "Set an assembly up as a machine CAM can drive: give the tool mount (a frame on the \
        spindle's nose, Z out of the spindle toward the work) and the table mount (a frame on the table, Z out \
        of it), each in its instance's own coordinates. The axes are detected from the mates between the mounts \
        (letters by direction, travel from the mates' limits); axes, actuators and controller then override \
        what was detected. One undo step. clear removes the definition. Returns the machine as get_machine does."
    )]
    async fn set_machine(
        &self,
        Parameters(p): Parameters<SetMachine>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetMachine(p)).await
    }

    #[tool(
        description = "Move a machine's axes to values by name (mm or degrees), and its actuators to values \
        or named positions. By default a preview: the view shows the machine there with the Machine Builder \
        open, and the document is not changed; commit moves the instances (one undo step). Returns every axis's \
        value, where the tool mount is over the table mount (tool_in_table: origin, Z and X in the table \
        mount's coordinates) and the axes beyond their travel (limit_hits)."
    )]
    async fn jog_machine(
        &self,
        Parameters(p): Parameters<JogMachine>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::JogMachine(p)).await
    }

    #[tool(
        description = "Describe a CAM Studio tab: its components and its jobs, each with its machine (name, \
        kind, dialect, axes, and whether it comes from the catalogue or from an assembly), its setups (program \
        number, machine mating) and their operations (tools with their numbers, toolpaths with their pattern, \
        whether each is calculated and its warnings; toolpaths are calculated for the tab that is open)."
    )]
    async fn get_cam(
        &self,
        Parameters(p): Parameters<GetCam>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetCam(p)).await
    }

    #[tool(
        description = "Choose the machine of a CAM Studio's job: a catalogue machine by name, or an assembly \
        of the document that set_machine set up (the job then follows the assembly as it changes; an assembly \
        that is not a working machine is refused with why). Returns the CAM Studio as get_cam does."
    )]
    async fn set_cam_machine(
        &self,
        Parameters(p): Parameters<SetCamMachine>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetCamMachine(p)).await
    }

    #[tool(
        description = "A tab's variables. A Part Studio: its Variable features in list order (name, \
        expr, value, the value with its unit, type, description, the feature's name, any error) and \
        the Variable Studios' variables it can use; a Variable Studio: its rows (with any error), \
        the tables it inserts and whether Part Studios can use it. Fields take a variable as #name."
    )]
    async fn get_variables(
        &self,
        Parameters(p): Parameters<GetVariables>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetVariables(p)).await
    }

    #[tool(
        description = "Change a variable by name (one undo step): its expr (an expression, or a \
        number in its type's unit), type or description. In a Part Studio it is a Variable feature \
        (add_feature's \"Variable\" makes one); in a Variable Studio, a row of its table, added at \
        the end if there is none of that name. Everything that uses it follows. Returns the tab's \
        variables as get_variables does."
    )]
    async fn set_variable(
        &self,
        Parameters(p): Parameters<SetVariable>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetVariable(p)).await
    }

    #[tool(
        description = "Delete a variable by name (one undo step): a Part Studio's Variable feature, \
        or a Variable Studio's row. Returns the tab's variables as get_variables does."
    )]
    async fn delete_variable(
        &self,
        Parameters(p): Parameters<DeleteVariable>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::DeleteVariable(p)).await
    }

    #[tool(
        description = "Add an empty Variable Studio tab (name omitted: \"Variable Studio 1\", …) \
        after the active tab, without making it active. Its variables (set_variable with its \
        name as `tab`) reach every Part Studio and Assembly of the document as #name."
    )]
    async fn add_variable_studio(
        &self,
        Parameters(p): Parameters<AddPartStudio>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddVariableStudio(p)).await
    }

    #[tool(
        description = "Make every Thread feature of a Part Studio cosmetic (cosmetic: true; the \
        part left plain and the thread drawn on it as a texture at its pitch, quick to rebuild) \
        or modelled (false; its helical groove cut), one undo step. A single thread is \
        edit_feature's `cosmetic`. Returns how many threads the studio has and how many are \
        cosmetic."
    )]
    async fn set_threads_cosmetic(
        &self,
        Parameters(p): Parameters<SetThreadsCosmetic>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetThreadsCosmetic(p)).await
    }

    #[tool(
        description = "The feature types add_feature takes (sketches are add_sketch's): each one's \
        name, the other names it answers to, and its fields. With `type`, that type's fields with \
        their defaults, the JSON add_feature's `params` are merged over (give only the fields \
        that differ). Needs no open document."
    )]
    async fn list_feature_types(
        &self,
        Parameters(p): Parameters<ListFeatureTypes>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ListFeatureTypes(p)).await
    }

    #[tool(description = "Add a Part Studio tab to the open document and make it the active tab.")]
    async fn add_part_studio(
        &self,
        Parameters(p): Parameters<AddPartStudio>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddPartStudio(p)).await
    }

    #[tool(
        description = "Add an empty Assembly tab to the open document (name omitted: the next default, \
        \"Assembly 2\"). insert_instance puts Part Studios or parts into it. Returns the assembly as \
        get_assembly does."
    )]
    async fn add_assembly(
        &self,
        Parameters(p): Parameters<AddPartStudio>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddAssembly(p)).await
    }

    #[tool(
        description = "Add a sketch on a default plane (Top, Front or Right) of a Part Studio, with rectangles, \
        circles, polygons, lines and arcs in the plane's 2D coordinates (mm). Top: x = world X, y = world Y \
        (normal +Z). Front: x = world X, y = world Z (normal -Y). Right: x = world Y, y = world Z (normal +X). \
        Outlines are closed loops of lines and arcs (rounded corners, fillets); circles inside a loop are \
        holes. Returns the sketch's name and its closed regions, each with a point inside it to pass to extrude."
    )]
    async fn add_sketch(
        &self,
        Parameters(p): Parameters<AddSketch>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddSketch(p)).await
    }

    #[tool(
        description = "Extrude regions of a sketch into a solid: a new part, or added to, removed from or \
        intersected with the parts it meets. Returns the feature's name, any rebuild error, and the Part \
        Studio's parts after it."
    )]
    async fn extrude(
        &self,
        Parameters(p): Parameters<Extrude>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::Extrude(p)).await
    }

    #[tool(
        description = "Add any feature to a Part Studio from JSON: its type and the fields that differ from \
        the type's defaults (lengths in mm, angles in degrees). Returns its name, any rebuild error and the parts."
    )]
    async fn add_feature(
        &self,
        Parameters(p): Parameters<AddFeature>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddFeature(p)).await
    }

    #[tool(
        description = "Change a feature: the given JSON fields are merged over its current ones."
    )]
    async fn edit_feature(
        &self,
        Parameters(p): Parameters<EditFeature>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::EditFeature(p)).await
    }

    #[tool(
        description = "Make any edit the sketch engine makes, on a sketch: geometry, trims and fillets, \
        mirrors and offsets, constraints, dimensions and text (the op's reference is in its doc). Returns the \
        ids of what the edit created and removed, the sketch's regions, and whether it is fully constrained or \
        has conflicting constraints or dimensions. Read a sketch's ids and state with get_feature."
    )]
    async fn edit_sketch(
        &self,
        Parameters(p): Parameters<EditSketch>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::EditSketch(p)).await
    }

    #[tool(
        description = "A feature's full JSON (its type and every field), to learn the format or edit it."
    )]
    async fn get_feature(
        &self,
        Parameters(p): Parameters<FeatureName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetFeature(p)).await
    }

    #[tool(description = "Rename a feature of a Part Studio (one undo step).")]
    async fn rename_feature(
        &self,
        Parameters(p): Parameters<RenameFeature>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::RenameFeature(p)).await
    }

    #[tool(description = "Show or hide a sketch or a Plane feature (its eye in the feature list).")]
    async fn set_feature_visible(
        &self,
        Parameters(p): Parameters<SetFeatureVisible>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetFeatureVisible(p)).await
    }

    #[tool(
        description = "A Part Studio's configuration (Onshape-style): its inputs (List: a table of named configurations; Checkbox: #name 1 or 0), each List's or Checkbox's configured parameters with their value in each row, the values the Part Studio shows now, and `configurable`: every parameter of its features that can be configured, by the name set_configuration takes."
    )]
    async fn get_configuration(
        &self,
        Parameters(p): Parameters<GetConfiguration>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetConfiguration(p)).await
    }

    #[tool(
        description = "Define a Part Studio's whole configuration (one undo step): its inputs in order (Lists and Checkboxes), each List's rows, the defaults, and each input's configured parameters with a value per row (the configuration table). A column can set a Variable feature's value; fields can name a Checkbox as #name. Returns the configuration as get_configuration does."
    )]
    async fn set_configuration(
        &self,
        Parameters(p): Parameters<SetConfiguration>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetConfiguration(p)).await
    }

    #[tool(
        description = "Pick the configuration a Part Studio shows (one undo step): input name → value. Its features take that configuration's values and rebuild; returns the parts after it."
    )]
    async fn set_active_configuration(
        &self,
        Parameters(p): Parameters<SetActiveConfiguration>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetActiveConfiguration(p)).await
    }

    #[tool(
        description = "Set the configuration of assembly instances of a configured Part Studio (one undo step): each builds its own copy of the studio in that configuration; mates stay. Null configuration: the instances follow the studio's active configuration."
    )]
    async fn set_instance_configuration(
        &self,
        Parameters(p): Parameters<SetInstanceConfiguration>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetInstanceConfiguration(p)).await
    }

    #[tool(
        description = "Move a Part Studio's rollback bar (one undo step): only the features above it are built, so the Part Studio shows what it was at that point. Give `index` (how many features stay above it) or `after` (a feature's name); neither: roll to the end. Returns where the bar is, the last feature built and the next one."
    )]
    async fn set_rollback(
        &self,
        Parameters(p): Parameters<SetRollback>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetRollback(p)).await
    }

    #[tool(
        description = "Scroll the Part Studio's feature list to a feature's row (opening its folder), as double-clicking its part in the view does. Returns once asked; the list scrolls over the next frames."
    )]
    async fn show_feature(
        &self,
        Parameters(p): Parameters<FeatureName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ShowFeature(p)).await
    }

    #[tool(
        description = "List the app's named UI nodes (panels, lists, buttons, the viewport area) with their on-screen rectangle in logical pixels (x, y of the top-left corner, w, h), whether they are shown, and their parent's name. Filter by part of the name. Use it to find what is laid out wrong: a panel taller than the window, a list that does not scroll."
    )]
    async fn get_ui_layout(
        &self,
        Parameters(p): Parameters<GetUiLayout>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetUiLayout(p)).await
    }

    #[tool(
        description = "Change this machine's preferences, as the Preferences dialog's OK does (they are saved): vsync (true: frames wait for the display's refresh; false: drawn as fast as they are made, so get_frame_stats shows what a frame costs); grid (off, crossed, lines); origin (hidden, dot, axes); frame_stats (off, fps, details: the panel at the view's bottom left); display_quality (automatic, draft, low, medium, full: how finely a big assembly's parts are drawn). Give only what changes; it answers with all the preferences in force."
    )]
    async fn set_preferences(
        &self,
        Parameters(p): Parameters<SetPreferences>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetPreferences(p)).await
    }

    #[tool(
        description = "Rename a part, set its colour ([r, g, b], with an optional alpha for \
        see-through parts such as glass; with `faces`, only those faces: a light, a grille), or hide or show it (a reference image in the way of a \
        screenshot). Returns the part's name and id."
    )]
    async fn set_part(
        &self,
        Parameters(p): Parameters<SetPart>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::SetPart(p)).await
    }

    #[tool(description = "Delete a feature.")]
    async fn delete_feature(
        &self,
        Parameters(p): Parameters<FeatureName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::DeleteFeature(p)).await
    }

    #[tool(
        description = "Every face of the Part Studio's parts: its reference (\"ref\", for features and \
        sketches), part, surface type, area, centre, plane normal, axis and radius."
    )]
    async fn list_faces(
        &self,
        Parameters(p): Parameters<PartStudio>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ListFaces(p)).await
    }

    #[tool(
        description = "What the user has selected in the 3D view, in the order selected (read only: the \
        selection doesn't change): the document and tab, \"mode\" (\"view\", or \"sketch\" while a sketch is \
        edited, whose own selection isn't reported), and each selected entity with its \"kind\" (face, edge, \
        vertex, part, plane, origin, feature, sketch_region, sketch_curve, sketch_point, pattern_instance, \
        assembly). Faces and edges come with the same \"ref\" as list_faces and list_edges give (the \
        feature tools take it, e.g. a fillet's or chamfer's entities; add_sketch's face takes a face's ref \
        to sketch a hole's points on it) and their geometry (centre and normal, axis and radius; ends and \
        length); a vertex with its position; a part with its id and name; a sketch's picks with its \
        sketch_id. Something a rebuild has since removed is \"stale\": true with \"why\". An empty \
        selection is an empty list."
    )]
    async fn get_selection(&self) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetSelection).await
    }

    #[tool(
        description = "Every edge of the Part Studio's parts: its reference (\"ref\", for fillets, chamfers \
        and directions), part, ends, length, and circle (centre, normal, radius) if it is one."
    )]
    async fn list_edges(
        &self,
        Parameters(p): Parameters<PartStudio>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ListEdges(p)).await
    }

    #[tool(
        description = "Every vertex of the Part Studio's parts: its reference (\"ref\", for a variable \
        fillet's \"vertices\": [{\"vertex\": ref, \"radius\": mm, \"expr\": \"2 mm\"}]), part and position."
    )]
    async fn list_vertices(
        &self,
        Parameters(p): Parameters<PartStudio>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ListVertices(p)).await
    }

    #[tool(description = "Undo the open document's last change.")]
    async fn undo(&self) -> Result<CallToolResult, ErrorData> {
        self.call(Call::Undo).await
    }

    #[tool(
        description = "Make a named version of the open document as it is now, to go back to later with restore_version."
    )]
    async fn create_version(
        &self,
        Parameters(p): Parameters<CreateVersion>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::CreateVersion(p)).await
    }

    #[tool(
        description = "List the open document's versions (name, description, history entry, time)."
    )]
    async fn list_versions(&self) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ListVersions).await
    }

    #[tool(
        description = "Put the whole open document back as it was at a version (one undoable step; the history and later versions are kept). Answers like get_document once the Part Studio has rebuilt."
    )]
    async fn restore_version(
        &self,
        Parameters(p): Parameters<VersionName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::RestoreVersion(p)).await
    }

    #[tool(
        description = "Import a STEP file as a new document (its parts in a Part Studio) and open it."
    )]
    async fn import_step(
        &self,
        Parameters(p): Parameters<ImportStep>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ImportStep(p)).await
    }

    #[tool(
        description = "Import a SolidWorks part (.sldprt) as a new document with its feature history \
        (sketches, extrudes, fillets … replayed as cadrs features) and open it; or an assembly \
        (.sldasm, its parts' files found beside it), each part a Part Studio and the assembly an \
        Assembly tab. When the history \
        doesn't rebuild the part SolidWorks saved, the saved body is kept in a Part Studio of its \
        own beside it. Returns the document and the import report, feature by feature."
    )]
    async fn import_solidworks(
        &self,
        Parameters(p): Parameters<ImportSolidWorks>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ImportSolidWorks(p)).await
    }

    #[tool(
        description = "Export the active tab (a Part Studio's parts, or an Assembly's instances where they \
        are) to one file, its format by the path's extension: .step, .igs, .brep, .stl, .obj or .glb \
        (glTF binary with each part's colour, in metres with +Y up). open_tab picks the tab. Returns \
        the path, the size and the parts written."
    )]
    async fn export_file(
        &self,
        Parameters(p): Parameters<ExportFile>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ExportFile(p)).await
    }

    #[tool(description = "Write the Part Studio's parts to a STEP file.")]
    async fn export_step(
        &self,
        Parameters(p): Parameters<ExportStep>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::ExportStep(p)).await
    }

    #[tool(
        description = "Run a script of UI steps in the app, as its scenario files do: Click(ui(\"name\")) on a \
        named element, Click(xyz(x, y, z)) on a 3D point, ClickAt(x, y), DoubleClick, RightClick, Drag(from, to), \
        MoveTo(x, y), Hover, Key(\"Ctrl+Z\"), Type(\"text\"), Wait(frames), WaitFor(\"name\"), \
        ExpectText(\"name\", \"text\"), Custom(\"command\") and Screenshot(\"label\"). Each step waits for the app \
        to settle. Returns the screenshots' paths (the last one as an image), or the step that failed."
    )]
    async fn run_scenario(
        &self,
        Parameters(p): Parameters<RunScenario>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::RunScenario(p)).await
    }

    #[tool(
        description = "A PCB Studio board: its outline's box, thickness, nets, every footprint (reference, \
        value, place in mm, angle, side, on the board or not, its pads with their place, net and drill), \
        counts of tracks, vias and zones, and the Part Studios it is derived into with their warnings \
        (components running into parts)."
    )]
    async fn get_board(
        &self,
        Parameters(p): Parameters<BoardName>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetBoard(p)).await
    }

    #[tool(
        description = "Fitting a board derived into a Part Studio: for each part, the pins and holes \
        standing square to the board (where their axes meet it, in the layout's mm, and radius), and the \
        collisions of its components with the parts."
    )]
    async fn get_board_fit(
        &self,
        Parameters(p): Parameters<BoardFit>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::GetBoardFit(p)).await
    }

    #[tool(
        description = "Derive a PCB Studio board into a Part Studio: the board's solid and its \
        components' 3D models as parts, at a mate connector or on a sketch's plane. It follows the layout."
    )]
    async fn derive_board(
        &self,
        Parameters(p): Parameters<DeriveBoard>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::DeriveBoard(p)).await
    }

    #[tool(
        description = "Create a PCB board from a Part Studio sketch: its outline is the sketch's largest \
        region (holes included) and follows the sketch; the board is derived onto the sketch's plane."
    )]
    async fn create_board_from_sketch(
        &self,
        Parameters(p): Parameters<CreateBoardFromSketch>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::CreateBoardFromSketch(p)).await
    }

    #[tool(
        description = "Move a footprint on a board (one undo step): to x, y (mm), angle, side; or with pad \
        and onto_part, so the pad is centred on a pin or hole of that part (in a Part Studio the board is \
        derived into). Its tracks' ends follow. Returns the board."
    )]
    async fn move_footprint(
        &self,
        Parameters(p): Parameters<MoveFootprint>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::MoveFootprint(p)).await
    }

    #[tool(
        description = "Add a footprint to a board: a copy of one on it, with a new reference, value, place \
        and pad nets."
    )]
    async fn add_footprint(
        &self,
        Parameters(p): Parameters<AddFootprint>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::AddFootprint(p)).await
    }

    #[tool(description = "Remove a footprint from a board, and its symbol from the schematic.")]
    async fn remove_footprint(
        &self,
        Parameters(p): Parameters<RemoveFootprint>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::RemoveFootprint(p)).await
    }

    #[tool(
        description = "Make a board's outline follow a Part Studio sketch (its largest region), moving the \
        layout's parts with the outline's centre; or, without a sketch, break the link."
    )]
    async fn link_outline(
        &self,
        Parameters(p): Parameters<LinkOutline>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::LinkOutline(p)).await
    }

    #[tool(
        description = "Take a screenshot of the whole cadrs window (toolbar, feature list, 3D view, dialogs) \
        as it is now, scaled to fit max_size pixels. Use it to check what a change looks like."
    )]
    async fn screenshot(
        &self,
        Parameters(p): Parameters<Screenshot>,
    ) -> Result<CallToolResult, ErrorData> {
        self.call(Call::Screenshot(p)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Cadrs {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "cadrs is a parametric CAD app (Onshape-style; units mm). A document has tabs (Part Studios, \
             Assemblies); a Part Studio has a feature list (sketches, extrudes, …) that rebuilds into parts. \
             Every change is an undoable step in the open document. Typical start: create_document, \
             add_sketch on Top, extrude its region, then get_document to check the parts and screenshot to see \
             them. What the user selected in the 3D view (\"this face\"): get_selection, whose refs the \
             feature tools take. PCB Studio boards: get_board, derive_board into a Part Studio, get_board_fit for the pins \
             and holes around, move_footprint (onto_part lines a pad up with a pin). Machines: an assembly whose \
             mates are a machine's axes becomes a machine with set_machine (get_machine, jog_machine to try it), \
             and a CAM Studio's job runs on it with set_cam_machine (get_cam).",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_binds_a_loopback_port() {
        let server = Server::start("127.0.0.1:0".parse().unwrap(), Access::Local).unwrap();
        assert!(server.url().starts_with("http://127.0.0.1:") && server.url().ends_with("/mcp"));
        assert!(server.try_next().is_none());
    }

    #[test]
    fn access_lets_in_only_who_it_should() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let (me, lan, other) = (ip("127.0.0.1"), ip("192.168.1.20"), ip("203.0.113.9"));
        // Local: this computer, by its own address or `localhost`, and no page of another site.
        let local = Access::Local;
        assert_eq!(local.listen_on(7680).to_string(), "127.0.0.1:7680");
        assert!(local.permits(me, Some("127.0.0.1:7680"), None).is_ok());
        assert!(local.permits(ip("::1"), Some("[::1]:7680"), None).is_ok());
        assert!(
            local
                .permits(me, Some("localhost:7680"), Some("http://localhost:5173"))
                .is_ok()
        );
        assert!(local.permits(lan, Some("127.0.0.1:7680"), None).is_err());
        // DNS rebinding: a name of the attacker's that resolves to this computer.
        assert!(local.permits(me, Some("evil.example:7680"), None).is_err());
        assert!(local.permits(me, None, None).is_err());
        assert!(
            local
                .permits(me, Some("127.0.0.1:7680"), Some("https://evil.example"))
                .is_err()
        );
        assert!(
            local
                .permits(me, Some("127.0.0.1:7680"), Some("null"))
                .is_err()
        );

        // Allowed: this computer and the listed addresses, reached by address.
        let allowed = Access::Allowed(vec![lan]);
        assert_eq!(allowed.listen_on(7680).to_string(), "0.0.0.0:7680");
        assert!(allowed.permits(me, Some("127.0.0.1:7680"), None).is_ok());
        assert!(allowed.permits(lan, Some("192.168.1.2:7680"), None).is_ok());
        assert!(
            allowed
                .permits(ip("::ffff:192.168.1.20"), Some("192.168.1.2:7680"), None)
                .is_ok()
        );
        assert!(
            allowed
                .permits(other, Some("192.168.1.2:7680"), None)
                .is_err()
        );
        assert!(
            allowed
                .permits(lan, Some("evil.example:7680"), None)
                .is_err()
        );
        assert!(
            allowed
                .permits(
                    lan,
                    Some("192.168.1.2:7680"),
                    Some("http://192.168.1.20:3000")
                )
                .is_ok()
        );
        assert!(
            allowed
                .permits(lan, Some("192.168.1.2:7680"), Some("https://evil.example"))
                .is_err()
        );

        // Open: no one is refused.
        let open = Access::Open;
        assert_eq!(open.listen_on(7680).to_string(), "0.0.0.0:7680");
        assert!(
            open.permits(other, Some("evil.example"), Some("https://evil.example"))
                .is_ok()
        );
    }

    /// The status line of the server's answer to a request with this `Host` (and `Origin`).
    fn status(port: u16, host: &str, origin: Option<&str>) -> String {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let origin = origin.map_or(String::new(), |o| format!("Origin: {o}\r\n"));
        write!(
            s,
            "GET /mcp HTTP/1.1\r\nHost: {host}\r\n{origin}Connection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        let _ = s.read_to_string(&mut answer);
        answer.lines().next().unwrap_or_default().to_string()
    }

    #[test]
    fn the_server_refuses_who_access_does_not_let_in() {
        let server = Server::start("127.0.0.1:0".parse().unwrap(), Access::Local).unwrap();
        let port = server.addr.port();
        let own = format!("127.0.0.1:{port}");
        // A page of another site, and a made-up name for this computer: 403. This computer's
        // own program: passed on to the MCP service (which answers something else).
        assert!(status(port, "evil.example", None).contains("403"));
        assert!(status(port, &own, Some("https://evil.example")).contains("403"));
        assert!(!status(port, &own, None).contains("403"));
        assert!(!status(port, &own, Some("http://localhost:5173")).contains("403"));
    }

    #[test]
    fn calls_reach_the_app_and_answers_reach_the_tool() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let cadrs = Cadrs::new(tx);
        let call = rt.spawn(async move { cadrs.call(Call::GetDocument).await });
        let req = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(req.call, Call::GetDocument));
        req.reply(Ok(serde_json::json!({ "name": "Doc" })));
        let result = rt.block_on(call).unwrap().unwrap();
        assert_ne!(result.is_error, Some(true));
        // An error answer is a tool error the assistant reads, not a protocol error.
        let (tx, rx) = mpsc::channel();
        let cadrs = Cadrs::new(tx);
        let call = rt.spawn(async move { cadrs.call(Call::GetDocument).await });
        rx.recv_timeout(Duration::from_secs(5))
            .unwrap()
            .reply(Err("no document is open".into()));
        assert_eq!(rt.block_on(call).unwrap().unwrap().is_error, Some(true));
        // A screenshot comes back as an image block and its caption.
        let (tx, rx) = mpsc::channel();
        let cadrs = Cadrs::new(tx);
        let call = rt.spawn(async move {
            cadrs
                .call(Call::Screenshot(Screenshot {
                    max_size: None,
                    view: None,
                    camera: None,
                }))
                .await
        });
        rx.recv_timeout(Duration::from_secs(5))
            .unwrap()
            .reply_image(vec![0x89, b'P', b'N', b'G'], "1600 × 1000".into());
        let result = rt.block_on(call).unwrap().unwrap();
        assert_eq!(result.content.len(), 2);
        assert!(
            result.content[0]
                .as_image()
                .is_some_and(|i| i.mime_type == "image/png")
        );
    }
}
