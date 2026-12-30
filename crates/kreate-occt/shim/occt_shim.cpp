// The C face of the OpenCASCADE calls Kreate makes: a handful of functions
// over an opaque shape, every one catching what OCCT throws and answering
// NULL (or 0) instead, so nothing C++ ever unwinds into Rust.
//
// A face is handed over as numbers (see `loops_face`); everything else is
// shapes in and shapes out. Lengths are metres, as Kreate keeps them; what
// OCCT can only do well in millimetres is done in them (`InMillimetres`).
// A shape that is handed in is left as it was: it is kept, and used again.
//
// OCCT works on shapes for one thread at a time, and on STEP files for one:
// lib.rs sees to both (`turn`, `file_turn`). A file may be read while shapes
// are worked on.

#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepBndLib.hxx>
#include <BRepBuilderAPI_Copy.hxx>
#include <BRepBuilderAPI_GTransform.hxx>
#include <BRepBuilderAPI_MakeEdge.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakePolygon.hxx>
#include <BRepBuilderAPI_MakeSolid.hxx>
#include <BRepBuilderAPI_MakeVertex.hxx>
#include <BRepBuilderAPI_MakeWire.hxx>
#include <BRepBuilderAPI_Sewing.hxx>
#include <BRepBuilderAPI_Transform.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepExtrema_DistShapeShape.hxx>
#include <BRepExtrema_ExtPC.hxx>
#include <BRepFilletAPI_MakeChamfer.hxx>
#include <BRepFilletAPI_MakeFillet.hxx>
#include <BRepGProp.hxx>
#include <Bnd_Box.hxx>
#include <BRepLib.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepOffsetAPI_DraftAngle.hxx>
#include <BRepOffsetAPI_MakePipeShell.hxx>
#include <BRepOffsetAPI_MakeThickSolid.hxx>
#include <BRepOffsetAPI_ThruSections.hxx>
#include <BRepPrimAPI_MakePrism.hxx>
#include <BRepPrimAPI_MakeRevol.hxx>
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <GCPnts_AbscissaPoint.hxx>
#include <GCPnts_QuasiUniformDeflection.hxx>
#include <GProp_GProps.hxx>
#include <GeomAPI_PointsToBSpline.hxx>
#include <GeomAbs_CurveType.hxx>
#include <GeomAbs_SurfaceType.hxx>
#include <Geom2d_Curve.hxx>
#include <Geom_BSplineCurve.hxx>
#include <HLRAlgo_Projector.hxx>
#include <HLRBRep_Algo.hxx>
#include <HLRBRep_HLRToShape.hxx>
#include <IFSelect_ReturnStatus.hxx>
#include <Interface_Static.hxx>
#include <Quantity_Color.hxx>
#include <STEPCAFControl_Reader.hxx>
#include <STEPCAFControl_Writer.hxx>
#include <STEPControl_Controller.hxx>
#include <STEPControl_Reader.hxx>
#include <STEPControl_Writer.hxx>
#include <ShapeExtend.hxx>
#include <ShapeFix_Face.hxx>
#include <ShapeFix_Shape.hxx>
#include <Standard_Failure.hxx>
#include <Standard_Version.hxx>
#include <TColStd_Array1OfInteger.hxx>
#include <TColStd_Array1OfReal.hxx>
#include <TColgp_Array1OfPnt.hxx>
#include <TCollection_AsciiString.hxx>
#include <TCollection_ExtendedString.hxx>
#include <TDF_Label.hxx>
#include <TDF_LabelSequence.hxx>
#include <TDataStd_Name.hxx>
#include <TDocStd_Document.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopLoc_Location.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <TopTools_ListOfShape.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Compound.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <TopoDS_Shell.hxx>
#include <TopoDS_Vertex.hxx>
#include <TopoDS_Wire.hxx>
#include <XCAFApp_Application.hxx>
#include <XCAFDoc_ColorTool.hxx>
#include <XCAFDoc_ColorType.hxx>
#include <XCAFDoc_DocumentTool.hxx>
#include <XCAFDoc_ShapeTool.hxx>
#include <gp_Ax2.hxx>
#include <gp_Circ.hxx>
#include <gp_Elips.hxx>
#include <gp_GTrsf.hxx>
#include <gp_Pln.hxx>
#include <gp_Trsf.hxx>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <mutex>
#include <queue>
#include <sstream>
#include <string>
#include <vector>

struct KShape {
    TopoDS_Shape shape;
};

struct KMesh {
    size_t verts;
    double* positions;  // xyz each
    size_t tris;
    uint32_t* indices;  // three each
    uint32_t* faces;    // the B-rep face each triangle is on, from 0
};

struct KHlrBuffer {
    size_t len;
    double* data;
};

struct KTopoSig {
    size_t count;
    double* data;  // 8 doubles per face (cx,cy,cz,nx,ny,nz,area,kind), or see kocc_edges_near
};

struct KXdeWriteNode {
    const KShape* shape;   // NULL for assembly/group node
    const char* name;
    int32_t parent_index;  // -1 for top-level
    int has_color;
    float color[3];        // RGB 0..1
};

struct KXdeReadPart {
    KShape* shape;         // NULL for assembly/group node
    char* name;            // heap-allocated UTF-8 string
    int32_t parent_index;  // -1 for top-level
    int has_color;
    float color[3];        // RGB 0..1
};

namespace {

KShape* wrap(const TopoDS_Shape& s) {
    if (s.IsNull()) return nullptr;
    return new KShape{s};
}

// A shape to work on in place of one that is kept: a boolean loosens the
// tolerances of what it is given, and one that fails leaves it unfit for the
// next. The surfaces and curves are shared, which nothing changes.
TopoDS_Shape own_copy(const TopoDS_Shape& s) {
    return BRepBuilderAPI_Copy(s, false, false).Shape();
}

double volume_of(const TopoDS_Shape& s) {
    GProp_GProps p;
    BRepGProp::VolumeProperties(s, p);
    return p.Mass();
}

// A copy of a shape in millimetres, to round, hollow, sweep or loft.
//
// These go by lengths of OCCT's own — how near a rounding has to come to its
// faces, how far apart two points are still one, from what angle on two faces
// meet in an edge and not smoothly — which are meant for millimetres. With
// metres they are a thousand times too coarse: a rounding under half a
// millimetre failed where two drums cross, and a drum hollowed to a wall of
// one millimetre came out broken, when the same shape a thousand times as
// large comes out right.
struct InMillimetres {
    static constexpr double SIZE = 1000.0;

    TopoDS_Shape body;

    explicit InMillimetres(const TopoDS_Shape& metres) : body(sized(metres, SIZE)) {}

    static TopoDS_Shape sized(const TopoDS_Shape& s, double by) {
        gp_Trsf t;
        t.SetScaleFactor(by);
        return BRepBuilderAPI_Transform(s, t, true).Shape();
    }

    // Three numbers in metres.
    static gp_Pnt point(const double* p) { return gp_Pnt(p[0] * SIZE, p[1] * SIZE, p[2] * SIZE); }

    // What was made of it, in metres again.
    static KShape* metres(const TopoDS_Shape& made) {
        return made.IsNull() ? nullptr : wrap(sized(made, 1.0 / SIZE));
    }
};

// One piece of a loop, read from `p`, as an edge in the plane z = 0.
// Returns the edge, or a null one; advances `p` past the piece.
TopoDS_Edge piece(const double*& p, const double* end) {
    auto take = [&](size_t n) -> const double* {
        if (p + n > end) throw Standard_Failure("short");
        const double* at = p;
        p += n;
        return at;
    };
    int kind = (int)*take(1);
    gp_Ax2 flat(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1));
    switch (kind) {
        case 0: {  // line: a, b
            const double* v = take(4);
            return BRepBuilderAPI_MakeEdge(gp_Pnt(v[0], v[1], 0), gp_Pnt(v[2], v[3], 0));
        }
        case 1: {  // arc: centre, radius, start, sweep (signed)
            const double* v = take(5);
            gp_Circ c(gp_Ax2(gp_Pnt(v[0], v[1], 0), gp_Dir(0, 0, 1)), v[2]);
            double a = v[3], s = v[4];
            if (s >= 0) return BRepBuilderAPI_MakeEdge(c, a, a + s);
            TopoDS_Edge e = BRepBuilderAPI_MakeEdge(c, a + s, a);
            e.Reverse();
            return e;
        }
        case 2: {  // circle: centre, radius
            const double* v = take(3);
            return BRepBuilderAPI_MakeEdge(gp_Circ(gp_Ax2(gp_Pnt(v[0], v[1], 0), gp_Dir(0, 0, 1)), v[2]));
        }
        case 3: {  // B-spline: degree, controls, knots, rational; then the numbers
            const double* h = take(4);
            int degree = (int)h[0], n = (int)h[1], k = (int)h[2];
            bool rational = h[3] != 0;
            const double* ctrl = take(2 * (size_t)n);
            const double* knots = take((size_t)k);
            const double* weights = rational ? take((size_t)n) : nullptr;
            TColgp_Array1OfPnt poles(1, n);
            for (int i = 0; i < n; i++) poles.SetValue(i + 1, gp_Pnt(ctrl[2 * i], ctrl[2 * i + 1], 0));
            // The flat knot vector as distinct knots and how often each comes.
            std::vector<double> u;
            std::vector<int> m;
            for (int i = 0; i < k; i++) {
                if (!u.empty() && std::fabs(knots[i] - u.back()) < 1e-12) m.back()++;
                else {
                    u.push_back(knots[i]);
                    m.push_back(1);
                }
            }
            TColStd_Array1OfReal uk(1, (int)u.size());
            TColStd_Array1OfInteger um(1, (int)m.size());
            for (size_t i = 0; i < u.size(); i++) {
                uk.SetValue((int)i + 1, u[i]);
                um.SetValue((int)i + 1, m[i]);
            }
            Handle(Geom_BSplineCurve) c;
            if (rational) {
                TColStd_Array1OfReal w(1, n);
                for (int i = 0; i < n; i++) w.SetValue(i + 1, weights[i]);
                c = new Geom_BSplineCurve(poles, w, uk, um, degree);
            } else {
                c = new Geom_BSplineCurve(poles, uk, um, degree);
            }
            return BRepBuilderAPI_MakeEdge(c);
        }
        case 4: {  // ellipse: centre, major half-axis, minor over major, start, sweep
            const double* v = take(7);
            double major = std::hypot(v[2], v[3]);
            gp_Elips e(gp_Ax2(gp_Pnt(v[0], v[1], 0), gp_Dir(0, 0, 1), gp_Dir(v[2], v[3], 0)), major, major * v[4]);
            double a = v[5], s = v[6];
            if (std::fabs(s) >= 2 * M_PI - 1e-12) return BRepBuilderAPI_MakeEdge(e);
            if (s >= 0) return BRepBuilderAPI_MakeEdge(e, a, a + s);
            TopoDS_Edge edge = BRepBuilderAPI_MakeEdge(e, a + s, a);
            edge.Reverse();
            return edge;
        }
        default:
            throw Standard_Failure("unknown piece");
    }
    (void)flat;
}

TopoDS_Wire wire(const double*& p, const double* end) {
    if (p >= end) throw Standard_Failure("short");
    int pieces = (int)*p++;
    BRepBuilderAPI_MakeWire w;
    for (int i = 0; i < pieces; i++) {
        TopoDS_Edge e = piece(p, end);
        if (e.IsNull()) throw Standard_Failure("edge");
        w.Add(e);
        if (!w.IsDone()) throw Standard_Failure("wire");
    }
    return w.Wire();
}

double edge_pick_tolerance(const TopoDS_Shape& shape) {
    Bnd_Box box;
    BRepBndLib::Add(shape, box);
    if (box.IsVoid()) return 1e-3;
    double x0, y0, z0, x1, y1, z1;
    box.Get(x0, y0, z0, x1, y1, z1);
    double dx = x1 - x0, dy = y1 - y0, dz = z1 - z0;
    double diag = std::sqrt(dx * dx + dy * dy + dz * dz);
    return std::max(1e-4, diag * 1e-2);
}

// The edges of a body, each with the faces beside it.
struct Edges {
    TopTools_IndexedMapOfShape all;
    TopTools_IndexedDataMapOfShapeListOfShape faces;

    explicit Edges(const TopoDS_Shape& shape) {
        TopExp::MapShapes(shape, TopAbs_EDGE, all);
        TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, faces);
    }

    const TopoDS_Edge& edge(int i) const { return TopoDS::Edge(all(i)); }

    // The two faces an edge lies between; false when it does not. The line a
    // round face closes along has the one face on both its sides: nobody who
    // looks at the body sees an edge there, and none can be rounded.
    bool between(int i, TopoDS_Face& a, TopoDS_Face& b) const {
        const TopoDS_Edge& e = edge(i);
        if (BRep_Tool::Degenerated(e) || !faces.Contains(e)) return false;
        a.Nullify();
        for (TopTools_ListIteratorOfListOfShape it(faces.FindFromKey(e)); it.More(); it.Next()) {
            if (a.IsNull()) {
                a = TopoDS::Face(it.Value());
            } else if (!it.Value().IsSame(a)) {
                b = TopoDS::Face(it.Value());
                return true;
            }
        }
        return false;
    }

    // The edge between two faces that a point is on, or nearest to within
    // `reach`; 0 for none.
    int at(const gp_Pnt& p, double reach) const;
};

// The point of an edge nearest to `from`, by its parameter, and how far it is:
// out of all reach for an edge that has no curve.
double nearest_on(const TopoDS_Edge& e, const TopoDS_Vertex& from, double& u) {
    try {
        BRepAdaptor_Curve c(e);
        gp_Pnt p = BRep_Tool::Pnt(from);
        double u0 = c.FirstParameter(), u1 = c.LastParameter();
        double d0 = p.Distance(c.Value(u0)), d1 = p.Distance(c.Value(u1));
        u = d0 <= d1 ? u0 : u1;
        double best = std::min(d0, d1);
        BRepExtrema_ExtPC inside(from, e);
        // None from the middle of a circle, where all of it is as far.
        for (int i = 1; inside.IsDone() && i <= inside.NbExt(); i++) {
            double d = std::sqrt(inside.SquareDistance(i));
            if (d < best) {
                best = d;
                u = inside.Parameter(i);
            }
        }
        return best;
    } catch (const Standard_Failure&) {
        return std::numeric_limits<double>::max();
    }
}

// Whether any of an edge can be within `reach` of a point: quick to tell of
// one that is far off.
bool may_reach(const TopoDS_Edge& e, const gp_Pnt& p, double reach) {
    if (reach >= 1e30) return true;
    Bnd_Box box, there;
    BRepBndLib::Add(e, box, false);
    there.Set(p);
    there.Enlarge(reach);
    return box.IsVoid() || !box.IsOut(there);
}

int Edges::at(const gp_Pnt& p, double reach) const {
    int best = 0;
    TopoDS_Vertex from = BRepBuilderAPI_MakeVertex(p);
    TopoDS_Face a, b;
    for (int i = 1; i <= all.Extent(); i++) {
        if (!between(i, a, b) || !may_reach(edge(i), p, reach)) continue;
        double u, d = nearest_on(edge(i), from, u);
        if (d <= reach) {
            reach = d;
            best = i;
        }
    }
    return best;
}

// The edges of a body the points are on, in metres, each once; all of them
// when there are none. `metres` is the body as it was handed over, `edges`
// those of its copy in millimetres.
std::vector<int> edges_at(
    const Edges& edges,
    const TopoDS_Shape& metres,
    const double* pts,
    size_t n
) {
    std::vector<int> out;
    if (n == 0 || !pts) {
        for (int i = 1; i <= edges.all.Extent(); i++) {
            if (!BRep_Tool::Degenerated(edges.edge(i))) out.push_back(i);
        }
        return out;
    }
    double reach = edge_pick_tolerance(metres) * InMillimetres::SIZE;
    for (size_t i = 0; i < n; i++) {
        int at = edges.at(InMillimetres::point(pts + 3 * i), reach);
        if (at > 0 && std::find(out.begin(), out.end(), at) == out.end()) out.push_back(at);
    }
    return out;
}

// The way out of the body that face `f` faces at the point of its edge `e`
// with parameter `u`, and the way from there into the face. False where there
// is none, as at the tip of a cone.
bool way_out(const TopoDS_Edge& e, const TopoDS_Face& f, double u, gp_Vec& out, gp_Vec& into) {
    for (TopExp_Explorer ex(f, TopAbs_EDGE); ex.More(); ex.Next()) {
        if (!ex.Current().IsSame(e)) continue;
        // As the face has it: which way round the face it goes.
        const TopoDS_Edge& own = TopoDS::Edge(ex.Current());
        double first, last;
        Handle(Geom2d_Curve) flat = BRep_Tool::CurveOnSurface(own, f, first, last);
        if (flat.IsNull()) return false;
        gp_Pnt2d at = flat->Value(u);
        gp_Pnt p;
        gp_Vec du, dv, along;
        BRepAdaptor_Surface(f, false).D1(at.X(), at.Y(), p, du, dv);
        BRepAdaptor_Curve(own).D1(u, p, along);
        if (du.Magnitude() <= 0.0 || dv.Magnitude() <= 0.0 || along.Magnitude() <= 0.0) return false;
        gp_Vec n = du.Normalized().Crossed(dv.Normalized());
        if (n.Magnitude() < 1e-9) return false;
        out = n.Normalized();
        if (f.Orientation() == TopAbs_REVERSED) out.Reverse();
        if (own.Orientation() == TopAbs_REVERSED) along.Reverse();
        into = out.Crossed(along.Normalized());
        return true;
    }
    return false;
}

// How the faces beside an edge stand where its parameter is `u`, as seven
// numbers: the ways out of the body that the two face, nought for one that
// has none, and 1 where they make an inside corner, as a pocket has round its
// floor.
void stand(const TopoDS_Edge& e, const TopoDS_Face& a, const TopoDS_Face& b, double u, std::vector<double>& to) {
    gp_Vec out_a, out_b, into_a, into_b;
    way_out(e, a, u, out_a, into_a);
    way_out(e, b, u, out_b, into_b);
    for (const gp_Vec& v : {out_a, out_b}) {
        to.push_back(v.X());
        to.push_back(v.Y());
        to.push_back(v.Z());
    }
    to.push_back(into_a.Dot(out_b) > 1e-9 ? 1.0 : 0.0);
}

int closest_face_index(const TopTools_IndexedMapOfShape& faces, const gp_Pnt& target) {
    int best = -1;
    double best_dist = std::numeric_limits<double>::max();
    TopoDS_Shape vtx = BRepBuilderAPI_MakeVertex(target);
    for (int i = 1; i <= faces.Extent(); i++) {
        const TopoDS_Face& f = TopoDS::Face(faces(i));
        BRepExtrema_DistShapeShape dist(vtx, f);
        if (dist.IsDone() && dist.NbSolution() > 0) {
            double d = dist.Value();
            if (d < best_dist) {
                best_dist = d;
                best = i;
            }
        }
    }
    return best;
}

gp_Dir face_mid_normal(const TopoDS_Face& f, gp_Pnt& out_center) {
    GProp_GProps props;
    BRepGProp::SurfaceProperties(f, props);
    out_center = props.CentreOfMass();
    BRepAdaptor_Surface surf(f);
    double u = 0.5 * (surf.FirstUParameter() + surf.LastUParameter());
    double v = 0.5 * (surf.FirstVParameter() + surf.LastVParameter());
    gp_Pnt p;
    gp_Vec du, dv;
    surf.D1(u, v, p, du, dv);
    gp_Vec n = du.Crossed(dv);
    if (n.Magnitude() < 1e-12) return gp_Dir(0, 0, 1);
    if (f.Orientation() == TopAbs_REVERSED) n.Reverse();
    return gp_Dir(n);
}

// The walls OCCT makes of `body` by moving its faces in by `wall`, `open` taken
// off; null when it cannot.
TopoDS_Shape moved_in(const TopoDS_Shape& body, const TopTools_ListOfShape& open, double wall) {
    try {
        // The tolerance is a share of the wall: OCCT also reads off the two
        // which edges are smooth ones, whose faces it moves as one, and with a
        // set tolerance those of a thin wall were nearly all of them.
        BRepOffsetAPI_MakeThickSolid mk;
        mk.MakeThickSolidByJoin(body, open, -wall, wall * 1e-3);
        return mk.IsDone() ? mk.Shape() : TopoDS_Shape();
    } catch (...) {
        return TopoDS_Shape();
    }
}

// `body` less the room inside it: that of `from`, its faces moved in by `wall`,
// let out through each of the flat faces `open` of `body`. Null when that room
// cannot be made, or an open face is not flat or has no room behind it.
TopoDS_Shape around_room(
    const TopoDS_Shape& body,
    const TopoDS_Shape& from,
    const TopTools_ListOfShape& open,
    double wall
) {
    TopoDS_Shape room = moved_in(from, TopTools_ListOfShape(), wall);
    if (room.IsNull()) return room;
    // What is made is the room, or only the skin of it.
    if (room.ShapeType() == TopAbs_SHELL) {
        room = BRepBuilderAPI_MakeSolid(TopoDS::Shell(room)).Solid();
    }
    if (!BRepCheck_Analyzer(room).IsValid()) return TopoDS_Shape();
    BRepLib::OrientClosedSolid(TopoDS::Solid(room));
    TopoDS_Shape out = body;
    TopTools_IndexedMapOfShape sides;
    TopExp::MapShapes(room, TopAbs_FACE, sides);
    for (TopTools_ListIteratorOfListOfShape it(open); it.More(); it.Next()) {
        BRepAdaptor_Surface flat(TopoDS::Face(it.Value()));
        if (flat.GetType() != GeomAbs_Plane) return TopoDS_Shape();
        gp_Pnt middle;
        gp_Dir n = face_mid_normal(TopoDS::Face(it.Value()), middle);
        // The room's side behind it: level with it, a wall in.
        bool through = false;
        for (int i = 1; i <= sides.Extent(); i++) {
            const TopoDS_Face& side = TopoDS::Face(sides(i));
            if (BRepAdaptor_Surface(side).GetType() != GeomAbs_Plane) continue;
            gp_Pnt at;
            gp_Dir m = face_mid_normal(side, at);
            double in = gp_Vec(at, middle).Dot(gp_Vec(n));
            if (m.Dot(n) < 1.0 - 1e-9 || std::abs(in - wall) > wall * 1e-3) continue;
            // …and of this face, not of another as high.
            TopoDS_Vertex corner;
            for (TopExp_Explorer v(side, TopAbs_VERTEX); v.More() && corner.IsNull(); v.Next()) {
                corner = TopoDS::Vertex(v.Current());
            }
            if (corner.IsNull()) continue;
            gp_Pnt over = BRep_Tool::Pnt(corner).Translated(gp_Vec(n) * wall);
            BRepExtrema_DistShapeShape off(BRepBuilderAPI_MakeVertex(over).Shape(), it.Value());
            if (!off.IsDone() || off.Value() > wall * 1e-2) continue;
            BRepPrimAPI_MakePrism way(side, gp_Vec(n) * (wall * 1.5));
            BRepAlgoAPI_Cut cut(out, way.Shape());
            if (!cut.IsDone()) return TopoDS_Shape();
            out = cut.Shape();
            through = true;
        }
        if (!through) return TopoDS_Shape();
    }
    BRepAlgoAPI_Cut walls(out, room);
    return walls.IsDone() ? walls.Shape() : TopoDS_Shape();
}

// The edges of `compound` as lines, arcs and, for any other curve, points no
// further than `fine` from it.
void emit_hlr_compound(
    const TopoDS_Shape& compound,
    double flags,
    double fine,
    std::vector<double>& out
) {
    if (compound.IsNull()) return;
    BRepLib::BuildCurves3d(compound);
    for (TopExp_Explorer ex(compound, TopAbs_EDGE); ex.More(); ex.Next()) {
        const TopoDS_Edge& e = TopoDS::Edge(ex.Current());
        if (BRep_Tool::Degenerated(e)) continue;
        BRepAdaptor_Curve c(e);
        double u0 = c.FirstParameter();
        double u1 = c.LastParameter();
        if (!std::isfinite(u0) || !std::isfinite(u1) || std::fabs(u1 - u0) < 1e-12) continue;
        GeomAbs_CurveType ct = c.GetType();
        if (ct == GeomAbs_Line) {
            gp_Pnt a = c.Value(u0);
            gp_Pnt b = c.Value(u1);
            if (a.Distance(b) < 1e-9) continue;
            // kind=0 (line): [0, flags, ax, ay, bx, by]
            out.push_back(0.0);
            out.push_back(flags);
            out.push_back(a.X());
            out.push_back(a.Y());
            out.push_back(b.X());
            out.push_back(b.Y());
        } else if (ct == GeomAbs_Circle) {
            gp_Circ circ = c.Circle();
            gp_Pnt ctr = circ.Location();
            double r = circ.Radius();
            gp_Pnt p0 = c.Value(u0);
            gp_Pnt pm = c.Value(0.5 * (u0 + u1));
            gp_Pnt p1 = c.Value(u1);
            double a0 = std::atan2(p0.Y() - ctr.Y(), p0.X() - ctr.X());
            double am = std::atan2(pm.Y() - ctr.Y(), pm.X() - ctr.X());
            double a1 = std::atan2(p1.Y() - ctr.Y(), p1.X() - ctr.X());
            double sweep = 0.0;
            if (std::fabs(u1 - u0) >= 2.0 * M_PI - 1e-5) {
                sweep = 2.0 * M_PI;
            } else {
                // Determine signed CCW sweep passing through midpoint angle `am`.
                auto wrap_pos = [](double d) {
                    while (d < 0.0) d += 2.0 * M_PI;
                    while (d >= 2.0 * M_PI) d -= 2.0 * M_PI;
                    return d;
                };
                double ccw_mid = wrap_pos(am - a0);
                double ccw_end = wrap_pos(a1 - a0);
                if (ccw_mid <= ccw_end + 1e-6) {
                    sweep = ccw_end;
                } else {
                    sweep = ccw_end - 2.0 * M_PI;
                }
            }
            // kind=1 (arc/circle): [1, flags, cx, cy, r, start, sweep]
            out.push_back(1.0);
            out.push_back(flags);
            out.push_back(ctr.X());
            out.push_back(ctr.Y());
            out.push_back(r);
            out.push_back(a0);
            out.push_back(sweep);
        } else {
            // General curve (ellipse, bspline, projected silhouette): adaptive polyline.
            GCPnts_QuasiUniformDeflection sampler(c, fine, u0, u1);
            std::vector<gp_Pnt> pts;
            if (sampler.IsDone() && sampler.NbPoints() >= 2) {
                for (int i = 1; i <= sampler.NbPoints(); i++) {
                    pts.push_back(c.Value(sampler.Parameter(i)));
                }
            } else {
                const int N = 16;
                for (int i = 0; i <= N; i++) {
                    double t = u0 + (u1 - u0) * (double)i / (double)N;
                    pts.push_back(c.Value(t));
                }
            }
            if (pts.size() >= 2) {
                // kind=2 (polyline): [2, flags, n_pts, x0, y0, x1, y1, ...]
                out.push_back(2.0);
                out.push_back(flags);
                out.push_back((double)pts.size());
                for (const gp_Pnt& pt : pts) {
                    out.push_back(pt.X());
                    out.push_back(pt.Y());
                }
            }
        }
    }
}

// The right to read numbers from text. A STEP file and a body brought back
// from text are read by two threads that otherwise share nothing, and up to
// OCCT 7.9 the parser both go through keeps the memory it works in for the
// whole program (`Standard_Strtod.cxx`; since 8.0 every thread has its own).
class NumberTurn {
#if OCC_VERSION_HEX < 0x080000
    static std::mutex& parser() {
        static std::mutex only;
        return only;
    }
    std::lock_guard<std::mutex> held{parser()};
#endif

public:
    NumberTurn() {}
};

// The text of a STEP file, all its numbers with it. Its shapes are made by
// the transfer that follows, which takes longer and reads none.
template <class Reader>
bool read_text(Reader& reader, const char* path) {
    NumberTurn turn;
    return reader.ReadFile(path) == IFSelect_RetDone;
}

// What a reader makes of the file it has read, all of it as one shape.
KShape* everything(STEPControl_Reader& reader) {
    reader.TransferRoots();
    return wrap(reader.OneShape());
}

}  // namespace

extern "C" {

// A face in the plane z = 0 from its loops: the count of loops, then each
// loop as its count of pieces and its pieces — see `piece` — the first loop
// the outside, the rest holes. NULL when it does not make a face.
KShape* kocc_face(const double* data, size_t len) {
    try {
        const double* p = data;
        const double* end = data + len;
        if (len == 0) return nullptr;
        int loops = (int)*p++;
        if (loops < 1) return nullptr;
        TopoDS_Wire outer = wire(p, end);
        BRepBuilderAPI_MakeFace f(gp_Pln(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1)), outer, true);
        for (int i = 1; i < loops; i++) f.Add(wire(p, end));
        if (!f.IsDone()) return nullptr;
        // Each hole wound against its outside, whichever way it was drawn.
        ShapeFix_Face fix(f.Face());
        fix.FixOrientation();
        fix.Perform();
        return wrap(fix.Face());
    } catch (...) {
        return nullptr;
    }
}

KShape* kocc_prism(const KShape* face, double dx, double dy, double dz) {
    try {
        BRepPrimAPI_MakePrism m(face->shape, gp_Vec(dx, dy, dz));
        return m.IsDone() ? wrap(m.Shape()) : nullptr;
    } catch (...) {
        return nullptr;
    }
}

KShape* kocc_revolve(const KShape* face, double px, double py, double pz, double dx, double dy, double dz, double angle) {
    try {
        gp_Ax1 axis(gp_Pnt(px, py, pz), gp_Dir(dx, dy, dz));
        BRepPrimAPI_MakeRevol m(face->shape, axis, angle);
        return m.IsDone() ? wrap(m.Shape()) : nullptr;
    } catch (...) {
        return nullptr;
    }
}

// 0 joins, 1 cuts `b` from `a`, 2 keeps what they share.
KShape* kocc_boolean(const KShape* a, const KShape* b, int op) {
    try {
        TopoDS_Shape x = own_copy(a->shape), y = own_copy(b->shape), out;
        switch (op) {
            case 0: {
                BRepAlgoAPI_Fuse f(x, y);
                if (!f.IsDone()) return nullptr;
                f.SimplifyResult();
                out = f.Shape();
                break;
            }
            case 1: {
                BRepAlgoAPI_Cut c(x, y);
                if (!c.IsDone()) return nullptr;
                c.SimplifyResult();
                out = c.Shape();
                break;
            }
            case 2: {
                BRepAlgoAPI_Common c(x, y);
                if (!c.IsDone()) return nullptr;
                out = c.Shape();
                break;
            }
            default:
                return nullptr;
        }
        return wrap(out);
    } catch (...) {
        return nullptr;
    }
}

// Rounds selected edges (or all edges when `n_pts == 0`) with constant `radius`.
KShape* kocc_fillet(const KShape* s, double radius, const double* edge_pts, size_t n_pts) {
    try {
        if (!s || radius <= 0.0) return nullptr;
        InMillimetres mm(s->shape);
        Edges edges(mm.body);
        std::vector<int> picked = edges_at(edges, s->shape, edge_pts, n_pts);
        if (picked.empty()) return nullptr;
        BRepFilletAPI_MakeFillet mf(mm.body);
        for (int i : picked) mf.Add(radius * InMillimetres::SIZE, edges.edge(i));
        mf.Build();
        return mf.IsDone() ? InMillimetres::metres(mf.Shape()) : nullptr;
    } catch (...) {
        return nullptr;
    }
}

// Whether `b` is further along than `a`: along X, or level there along Y, or
// along Z.
static bool further(const gp_Pnt& a, const gp_Pnt& b) {
    const double LEVEL = 1e-3;
    if (std::fabs(b.X() - a.X()) > LEVEL) return b.X() > a.X();
    if (std::fabs(b.Y() - a.Y()) > LEVEL) return b.Y() > a.Y();
    return b.Z() >= a.Z();
}

// Rounds selected edges (or all edges when `n_pts == 0`) with a radius that
// goes evenly from `r1` at one end of each run of them to `r2` at the other:
// `r1` is where it is least far along (see `further`). A run that closes has
// no ends, and nothing is made.
KShape* kocc_fillet_between(const KShape* s, double r1, double r2, const double* edge_pts, size_t n_pts) {
    try {
        if (!s || r1 <= 0.0 || r2 <= 0.0) return nullptr;
        InMillimetres mm(s->shape);
        Edges edges(mm.body);
        std::vector<int> picked = edges_at(edges, s->shape, edge_pts, n_pts);
        if (picked.empty()) return nullptr;
        BRepFilletAPI_MakeFillet mf(mm.body);
        for (int i : picked) {
            const TopoDS_Edge& e = edges.edge(i);
            // Smoothly on from one that is in already.
            if (mf.Contour(e) > 0) continue;
            mf.Add(e);
            int run = mf.Contour(e);
            if (run <= 0 || mf.Closed(run)) return nullptr;
            TopoDS_Vertex first = mf.FirstVertex(run), last = mf.LastVertex(run);
            bool on = further(BRep_Tool::Pnt(first), BRep_Tool::Pnt(last));
            double a = (on ? r1 : r2) * InMillimetres::SIZE, b = (on ? r2 : r1) * InMillimetres::SIZE;
            if (mf.NbEdges(run) == 1) {
                mf.SetRadius(a, b, run, 1);
                continue;
            }
            // Through more than one: what it is by then where each meets the
            // next.
            TopTools_IndexedMapOfShape ends;
            for (int k = 1; k <= mf.NbEdges(run); k++) TopExp::MapShapes(mf.Edge(run, k), TopAbs_VERTEX, ends);
            for (int k = 1; k <= ends.Extent(); k++) {
                const TopoDS_Vertex& v = TopoDS::Vertex(ends(k));
                mf.SetRadius(a + (b - a) * mf.RelativeAbscissa(run, v), run, v);
            }
        }
        mf.Build();
        return mf.IsDone() ? InMillimetres::metres(mf.Shape()) : nullptr;
    } catch (...) {
        return nullptr;
    }
}

// Cuts selected edges (or all edges when `n_pts == 0`) back by `d1` along the
// first of the two faces beside each, and by `d2` along the second.
KShape* kocc_chamfer_two(
    const KShape* s,
    double d1,
    double d2,
    const double* edge_pts,
    size_t n_pts
) {
    try {
        if (!s || d1 <= 0.0 || d2 <= 0.0) return nullptr;
        InMillimetres mm(s->shape);
        Edges edges(mm.body);
        std::vector<int> picked = edges_at(edges, s->shape, edge_pts, n_pts);
        if (picked.empty()) return nullptr;
        BRepFilletAPI_MakeChamfer mc(mm.body);
        for (int i : picked) {
            const TopoDS_Edge& e = edges.edge(i);
            const TopTools_ListOfShape& beside = edges.faces.FindFromKey(e);
            if (beside.IsEmpty()) continue;
            mc.Add(d1 * InMillimetres::SIZE, d2 * InMillimetres::SIZE, e, TopoDS::Face(beside.First()));
        }
        mc.Build();
        return mc.IsDone() ? InMillimetres::metres(mc.Shape()) : nullptr;
    } catch (...) {
        return nullptr;
    }
}

// Cuts selected edges (or all edges when `n_pts == 0`) back evenly by `dist`.
KShape* kocc_chamfer(const KShape* s, double dist, const double* edge_pts, size_t n_pts) {
    return kocc_chamfer_two(s, dist, dist, edge_pts, n_pts);
}

// Hollows a solid inward by `thickness` (> 0). Removes either the faces of the
// places `open`, as `kocc_face_signatures` lists them, or, when `n_open == 0`
// and `has_dir != 0`, the extreme face facing `(dx, dy, dz)`. `core`, when given, is the body its room is made
// from in its place: the same body before its edges were rounded by less than a
// wall, which are sharp again inside.
KShape* kocc_shell(
    const KShape* s,
    const KShape* core,
    double thickness,
    const uint32_t* open,
    size_t n_open,
    int has_dir,
    double dx,
    double dy,
    double dz
) {
    try {
        if (!s || thickness <= 0.0) return nullptr;
        InMillimetres mm(s->shape);
        const double wall = thickness * InMillimetres::SIZE;
        TopTools_IndexedMapOfShape faces;
        TopExp::MapShapes(mm.body, TopAbs_FACE, faces);
        if (faces.Extent() == 0) return nullptr;
        TopTools_ListOfShape to_remove;
        if (n_open > 0 && open) {
            std::vector<uint32_t> picked(open, open + n_open);
            std::sort(picked.begin(), picked.end());
            picked.erase(std::unique(picked.begin(), picked.end()), picked.end());
            for (uint32_t i : picked) {
                if ((int)i < faces.Extent()) to_remove.Append(faces((int)i + 1));
            }
        } else if (has_dir) {
            gp_Vec want(dx, dy, dz);
            if (want.Magnitude() < 1e-12) return nullptr;
            gp_Dir wdir(want);
            double best_proj = -std::numeric_limits<double>::max();
            int best_idx = -1;
            for (int i = 1; i <= faces.Extent(); i++) {
                const TopoDS_Face& f = TopoDS::Face(faces(i));
                gp_Pnt ctr;
                gp_Dir n = face_mid_normal(f, ctr);
                if (n.Dot(wdir) > 0.98) {
                    double proj = ctr.XYZ().Dot(wdir.XYZ());
                    if (proj > best_proj) {
                        best_proj = proj;
                        best_idx = i;
                    }
                }
            }
            if (best_idx > 0) to_remove.Append(faces(best_idx));
        }
        const double whole = volume_of(mm.body);
        // Walls are something, and less than the whole. Where the moved faces
        // no longer meet, the body can come back as it was, or empty, and the
        // checker has nothing to say against either.
        auto walls = [&](const TopoDS_Shape& made) {
            if (made.IsNull()) return false;
            double left = volume_of(made);
            return left > 0.0 && left < whole * (1.0 - 1e-6) && BRepCheck_Analyzer(made).IsValid();
        };
        if (!core && !to_remove.IsEmpty()) {
            TopoDS_Shape made = moved_in(mm.body, to_remove, wall);
            if (walls(made)) return InMillimetres::metres(made);
        }
        // Where an open face runs smoothly into those beside it, as it does
        // when its own edges are rounded, their offsets never meet the edge it
        // leaves. The room is made whole then, let out through the open faces,
        // and taken away.
        TopoDS_Shape from = core ? InMillimetres(core->shape).body : mm.body;
        TopoDS_Shape made = around_room(mm.body, from, to_remove, wall);
        return walls(made) ? InMillimetres::metres(made) : nullptr;
    } catch (...) {
        return nullptr;
    }
}

// Carries a flat face along the straight legs between the points of a path,
// from where it stands at the first of them. At a corner the legs meet as two
// mitred mouldings do, and nothing twists but where the path turns. The
// face's holes are carried the same way and taken out. `closed`: the last
// point leads back to the first.
KShape* kocc_sweep(const KShape* profile, const double* spine_pts, size_t n_pts, int closed) {
    try {
        if (!profile || !spine_pts || n_pts < 2) return nullptr;
        if (profile->shape.ShapeType() != TopAbs_FACE) return nullptr;
        std::vector<TopoDS_Vertex> stops;
        gp_Pnt last;
        for (size_t i = 0; i < n_pts; i++) {
            gp_Pnt p = InMillimetres::point(spine_pts + 3 * i);
            if (!stops.empty() && p.Distance(last) < 1e-6) continue;
            stops.push_back(BRepBuilderAPI_MakeVertex(p));
            last = p;
        }
        if (closed) {
            while (stops.size() > 1 && last.Distance(BRep_Tool::Pnt(stops.front())) < 1e-6) {
                stops.pop_back();
                last = BRep_Tool::Pnt(stops.back());
            }
            if (stops.size() < 3) return nullptr;
            stops.push_back(stops.front());
        }
        if (stops.size() < 2) return nullptr;
        BRepBuilderAPI_MakeWire path;
        for (size_t i = 0; i + 1 < stops.size(); i++) {
            path.Add(BRepBuilderAPI_MakeEdge(stops[i], stops[i + 1]));
        }
        if (!path.IsDone()) return nullptr;
        TopoDS_Wire spine = path.Wire();
        auto carried = [&](const TopoDS_Wire& ring) -> TopoDS_Shape {
            BRepOffsetAPI_MakePipeShell pipe(spine);
            // As it comes, a corner only shears the section it is carried
            // round, and the next leg is thinner by the turn.
            pipe.SetTransitionMode(BRepBuilderAPI_RightCorner);
            pipe.Add(ring, false, false);
            pipe.Build();
            return pipe.IsDone() && pipe.MakeSolid() ? pipe.Shape() : TopoDS_Shape();
        };
        TopoDS_Face face = TopoDS::Face(InMillimetres(profile->shape).body);
        TopoDS_Wire outside = BRepTools::OuterWire(face);
        TopoDS_Shape made = carried(outside);
        for (TopExp_Explorer ex(face, TopAbs_WIRE); ex.More() && !made.IsNull(); ex.Next()) {
            if (ex.Current().IsSame(outside)) continue;
            TopoDS_Shape hole = carried(TopoDS::Wire(ex.Current()));
            if (hole.IsNull()) return nullptr;
            BRepAlgoAPI_Cut hollow(made, hole);
            if (!hollow.IsDone()) return nullptr;
            made = hollow.Shape();
        }
        return InMillimetres::metres(made);
    } catch (...) {
        return nullptr;
    }
}

// Lofts a solid or shell through the outsides of `n >= 2` sections, in order.
KShape* kocc_loft(const KShape* const* sections, size_t n, int solid, int ruled) {
    try {
        if (!sections || n < 2) return nullptr;
        BRepOffsetAPI_ThruSections loft(solid != 0, ruled != 0, 1e-6);
        for (size_t i = 0; i < n; i++) {
            if (!sections[i]) return nullptr;
            TopoDS_Shape section = InMillimetres(sections[i]->shape).body;
            TopoDS_Wire w;
            if (section.ShapeType() == TopAbs_FACE) {
                w = BRepTools::OuterWire(TopoDS::Face(section));
            } else {
                TopExp_Explorer ex(section, TopAbs_WIRE);
                if (ex.More()) w = TopoDS::Wire(ex.Current());
            }
            if (w.IsNull()) return nullptr;
            loft.AddWire(w);
        }
        loft.Build();
        return loft.IsDone() ? InMillimetres::metres(loft.Shape()) : nullptr;
    } catch (...) {
        return nullptr;
    }
}

// Applies a mold draft angle (radians) to side faces roughly parallel to the pull
// direction `(dx, dy, dz)` anchored at neutral plane point `(nx, ny, nz)`.
KShape* kocc_draft(
    const KShape* s,
    double angle,
    double dx,
    double dy,
    double dz,
    double nx,
    double ny,
    double nz
) {
    try {
        if (!s || std::fabs(angle) < 1e-9) return nullptr;
        gp_Vec pv(dx, dy, dz);
        if (pv.Magnitude() < 1e-12) return nullptr;
        gp_Dir pull(pv);
        gp_Pln neutral(gp_Pnt(nx, ny, nz), pull);
        BRepOffsetAPI_DraftAngle da(s->shape);
        TopTools_IndexedMapOfShape faces;
        TopExp::MapShapes(s->shape, TopAbs_FACE, faces);
        int added = 0;
        for (int i = 1; i <= faces.Extent(); i++) {
            const TopoDS_Face& f = TopoDS::Face(faces(i));
            gp_Pnt ctr;
            gp_Dir fn = face_mid_normal(f, ctr);
            if (std::fabs(fn.Dot(pull)) < 0.25) {
                da.Add(f, pull, angle, neutral);
                if (da.AddDone()) added++;
                else da.Remove(f);
            }
        }
        if (added == 0) return nullptr;
        da.Build();
        if (!da.IsDone()) return nullptr;
        return wrap(da.Shape());
    } catch (...) {
        return nullptr;
    }
}

// `s` through the affine map whose rows are m[0..4], m[4..8], m[8..12].
// A map that keeps angles moves the shape exactly; one that stretches it
// unevenly makes its surfaces general ones.
KShape* kocc_transform(const KShape* s, const double* m) {
    try {
        gp_GTrsf g;
        g.SetValue(1, 1, m[0]);
        g.SetValue(1, 2, m[1]);
        g.SetValue(1, 3, m[2]);
        g.SetValue(1, 4, m[3]);
        g.SetValue(2, 1, m[4]);
        g.SetValue(2, 2, m[5]);
        g.SetValue(2, 3, m[6]);
        g.SetValue(2, 4, m[7]);
        g.SetValue(3, 1, m[8]);
        g.SetValue(3, 2, m[9]);
        g.SetValue(3, 3, m[10]);
        g.SetValue(3, 4, m[11]);
        // Columns' lengths and angles: a similarity when they are equal and
        // square to one another.
        gp_XYZ c0(m[0], m[4], m[8]), c1(m[1], m[5], m[9]), c2(m[2], m[6], m[10]);
        double l0 = c0.Modulus(), l1 = c1.Modulus(), l2 = c2.Modulus();
        bool similar = std::fabs(l0 - l1) < 1e-12 * l0 && std::fabs(l0 - l2) < 1e-12 * l0 &&
                       std::fabs(c0.Dot(c1)) < 1e-12 * l0 * l1 && std::fabs(c0.Dot(c2)) < 1e-12 * l0 * l2 &&
                       std::fabs(c1.Dot(c2)) < 1e-12 * l1 * l2 && l0 > 0;
        if (similar) {
            gp_Trsf t;
            t.SetValues(m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8], m[9], m[10], m[11]);
            BRepBuilderAPI_Transform b(s->shape, t, true);
            return b.IsDone() ? wrap(b.Shape()) : nullptr;
        }
        BRepBuilderAPI_GTransform b(s->shape, g, true);
        return b.IsDone() ? wrap(b.Shape()) : nullptr;
    } catch (...) {
        return nullptr;
    }
}

double kocc_volume(const KShape* s) {
    try {
        return volume_of(s->shape);
    } catch (...) {
        return NAN;
    }
}

// How much surface `s` has and where the middle of it is: the area, x, y, z.
// 1 when it could be measured.
int kocc_surface(const KShape* s, double out[4]) {
    try {
        if (!s || !out) return 0;
        GProp_GProps p;
        BRepGProp::SurfaceProperties(s->shape, p);
        gp_Pnt c = p.CentreOfMass();
        out[0] = p.Mass();
        out[1] = c.X();
        out[2] = c.Y();
        out[3] = c.Z();
        return 1;
    } catch (...) {
        return 0;
    }
}

int kocc_valid(const KShape* s) {
    try {
        BRepCheck_Analyzer a(s->shape);
        return a.IsValid() ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

size_t kocc_count_faces(const KShape* s) {
    TopTools_IndexedMapOfShape m;
    TopExp::MapShapes(s->shape, TopAbs_FACE, m);
    return (size_t)m.Extent();
}

size_t kocc_count_edges(const KShape* s) {
    TopTools_IndexedMapOfShape m;
    TopExp::MapShapes(s->shape, TopAbs_EDGE, m);
    return (size_t)m.Extent();
}

// Returns geometric signatures of all faces in `s`:
// 8 doubles per face: [cx, cy, cz, nx, ny, nz, area, surface_kind].
KTopoSig* kocc_face_signatures(const KShape* s) {
    try {
        TopTools_IndexedMapOfShape faces;
        TopExp::MapShapes(s->shape, TopAbs_FACE, faces);
        std::vector<double> out;
        out.reserve((size_t)faces.Extent() * 8);
        for (int i = 1; i <= faces.Extent(); i++) {
            const TopoDS_Face& f = TopoDS::Face(faces(i));
            GProp_GProps props;
            BRepGProp::SurfaceProperties(f, props);
            gp_Pnt ctr;
            gp_Dir n = face_mid_normal(f, ctr);
            BRepAdaptor_Surface surf(f);
            out.push_back(ctr.X());
            out.push_back(ctr.Y());
            out.push_back(ctr.Z());
            out.push_back(n.X());
            out.push_back(n.Y());
            out.push_back(n.Z());
            out.push_back(props.Mass());
            out.push_back((double)(int)surf.GetType());
        }
        KTopoSig* sig = (KTopoSig*)std::malloc(sizeof(KTopoSig));
        sig->count = (size_t)faces.Extent();
        sig->data = (double*)std::malloc(sizeof(double) * (out.size() + 1));
        std::memcpy(sig->data, out.data(), sizeof(double) * out.size());
        return sig;
    } catch (...) {
        return nullptr;
    }
}

// The face of a body that is nearest to a point, by its place among them as
// `kocc_face_signatures` lists them, from nought; below nought for none.
int kocc_face_at(const KShape* s, double x, double y, double z) {
    try {
        if (!s) return -1;
        TopTools_IndexedMapOfShape faces;
        TopExp::MapShapes(s->shape, TopAbs_FACE, faces);
        int at = closest_face_index(faces, gp_Pnt(x, y, z));
        return at > 0 ? at - 1 : -1;
    } catch (...) {
        return -1;
    }
}

// The faces of a body that go round an axis at one distance or evenly nearer:
// drums and cones, 15 doubles for each: a point of the axis and its way; how
// far along it from there the face starts and ends; how far from it the face is
// at each; how much of a turn it goes round, in radians; whether the body is
// outside it, as it is about a hole; and the way its middle lies from the axis.
KTopoSig* kocc_barrels(const KShape* s) {
    try {
        if (!s) return nullptr;
        std::vector<double> out;
        for (TopExp_Explorer it(s->shape, TopAbs_FACE); it.More(); it.Next()) {
            const TopoDS_Face& f = TopoDS::Face(it.Current());
            BRepAdaptor_Surface surf(f);
            GeomAbs_SurfaceType kind = surf.GetType();
            if (kind != GeomAbs_Cylinder && kind != GeomAbs_Cone) continue;
            double u0, u1, v0, v1;
            BRepTools::UVBounds(f, u0, u1, v0, v1);
            gp_Ax3 at = kind == GeomAbs_Cylinder ? surf.Cylinder().Position() : surf.Cone().Position();
            double lo = v0, hi = v1, a, b;
            if (kind == GeomAbs_Cylinder) {
                a = b = surf.Cylinder().Radius();
            } else {
                double half = surf.Cone().SemiAngle();
                double r = surf.Cone().RefRadius();
                a = std::abs(r + v0 * std::sin(half));
                b = std::abs(r + v1 * std::sin(half));
                lo = v0 * std::cos(half);
                hi = v1 * std::cos(half);
            }
            bool hole = (f.Orientation() == TopAbs_REVERSED) == (bool)at.Direct();
            const gp_Pnt& p = at.Location();
            const gp_Dir& d = at.Direction();
            // The way its middle lies from the axis.
            double um = (u0 + u1) * 0.5;
            gp_XYZ m = at.XDirection().XYZ() * std::cos(um) + at.YDirection().XYZ() * std::sin(um);
            for (double x : {p.X(), p.Y(), p.Z(), d.X(), d.Y(), d.Z(), lo, hi, a, b, u1 - u0,
                             hole ? 1.0 : 0.0, m.X(), m.Y(), m.Z()})
                out.push_back(x);
        }
        KTopoSig* sig = (KTopoSig*)std::malloc(sizeof(KTopoSig));
        sig->count = out.size() / 15;
        sig->data = (double*)std::malloc(sizeof(double) * (out.size() + 1));
        std::memcpy(sig->data, out.data(), sizeof(double) * out.size());
        return sig;
    } catch (...) {
        return nullptr;
    }
}

// The edges between two faces of a body that come within `within` of a point,
// as they are met from there, 29 doubles for each: its place among all the
// body's edges; its start, middle and end; its length and its kind of curve;
// how its faces stand at its middle (see `stand`); its point nearest to the
// one asked from, and how they stand there.
KTopoSig* kocc_edges_near(const KShape* s, double px, double py, double pz, double within) {
    try {
        if (!s) return nullptr;
        const size_t EACH = 29;
        Edges edges(s->shape);
        gp_Pnt p(px, py, pz);
        TopoDS_Vertex from = BRepBuilderAPI_MakeVertex(p);
        TopoDS_Face fa, fb;
        std::vector<double> out;
        auto put = [&out](const gp_Pnt& q) {
            out.push_back(q.X());
            out.push_back(q.Y());
            out.push_back(q.Z());
        };
        for (int i = 1; i <= edges.all.Extent(); i++) {
            const TopoDS_Edge& e = edges.edge(i);
            if (!edges.between(i, fa, fb) || !may_reach(e, p, within)) continue;
            size_t before = out.size();
            try {
                double met;
                if (nearest_on(e, from, met) > within) continue;
                BRepAdaptor_Curve c(e);
                double u0 = c.FirstParameter(), u1 = c.LastParameter();
                double mid = 0.5 * (u0 + u1);
                out.push_back((double)(i - 1));
                put(c.Value(u0));
                put(c.Value(mid));
                put(c.Value(u1));
                out.push_back(GCPnts_AbscissaPoint::Length(c));
                out.push_back((double)(int)c.GetType());
                stand(e, fa, fb, mid, out);
                put(c.Value(met));
                stand(e, fa, fb, met, out);
            } catch (...) {
                // An edge that cannot be told of keeps nobody from the rest.
                out.resize(before);
            }
        }
        KTopoSig* sig = (KTopoSig*)std::malloc(sizeof(KTopoSig));
        sig->count = out.size() / EACH;
        sig->data = (double*)std::malloc(sizeof(double) * (out.size() + 1));
        std::memcpy(sig->data, out.data(), sizeof(double) * out.size());
        return sig;
    } catch (...) {
        return nullptr;
    }
}

void kocc_topo_sig_free(KTopoSig* sig) {
    if (!sig) return;
    std::free(sig->data);
    std::free(sig);
}

// Projects `s` through OCCT's exact Hidden-Line Removal engine (`HLRBRep_Algo`)
// along view direction `view` with horizontal right axis `x_axis`.
// Flags bitmask: bit 0 = hidden, bit 1 = silhouette/smooth outline.
KHlrBuffer* kocc_project_hlr(
    const KShape* s,
    double vx,
    double vy,
    double vz,
    double rx,
    double ry,
    double rz
) {
    try {
        if (!s) return nullptr;
        gp_Vec vv(vx, vy, vz);
        gp_Vec rv(rx, ry, rz);
        if (vv.Magnitude() < 1e-12 || rv.Magnitude() < 1e-12) return nullptr;
        gp_Ax2 cs(gp_Pnt(0, 0, 0), gp_Dir(vv), gp_Dir(rv));
        Handle(HLRBRep_Algo) hlr = new HLRBRep_Algo();
        hlr->Add(s->shape);
        hlr->Projector(HLRAlgo_Projector(cs));
        hlr->Update();
        hlr->Hide();
        HLRBRep_HLRToShape shapes(hlr);
        // A view fills much the same room on its sheet however small the part
        // is: a tenth of a millimetre is nothing to a cabinet, and makes a
        // hexagon of a 3 mm hole seen aslant.
        double fine = 1e-4;
        Bnd_Box box;
        BRepBndLib::Add(s->shape, box, false);
        if (!box.IsVoid()) fine = std::min(fine, 2e-4 * std::sqrt(box.SquareExtent()));
        std::vector<double> out;
        emit_hlr_compound(shapes.VCompound(), 0.0, fine, out);         // visible sharp
        emit_hlr_compound(shapes.OutLineVCompound(), 2.0, fine, out);  // visible silhouette
        emit_hlr_compound(shapes.HCompound(), 1.0, fine, out);         // hidden sharp
        emit_hlr_compound(shapes.OutLineHCompound(), 3.0, fine, out);  // hidden silhouette
        KHlrBuffer* buf = (KHlrBuffer*)std::malloc(sizeof(KHlrBuffer));
        buf->len = out.size();
        buf->data = (double*)std::malloc(sizeof(double) * (out.size() + 1));
        if (!out.empty()) std::memcpy(buf->data, out.data(), sizeof(double) * out.size());
        return buf;
    } catch (...) {
        return nullptr;
    }
}

void kocc_hlr_free(KHlrBuffer* b) {
    if (!b) return;
    std::free(b->data);
    std::free(b);
}

// The shape as triangles no further than `deflection` from it, each with
// the face it is on. NULL when it cannot be meshed. Free with
// `kocc_mesh_free`.
KMesh* kocc_mesh(const KShape* s, double deflection, double angle) {
    try {
        BRepMesh_IncrementalMesh mesher(s->shape, deflection, false, angle, true);
        TopTools_IndexedMapOfShape faces;
        TopExp::MapShapes(s->shape, TopAbs_FACE, faces);
        std::vector<double> pos;
        std::vector<uint32_t> idx, face;
        for (int i = 1; i <= faces.Extent(); i++) {
            const TopoDS_Face& f = TopoDS::Face(faces(i));
            TopLoc_Location loc;
            Handle(Poly_Triangulation) t = BRep_Tool::Triangulation(f, loc);
            if (t.IsNull()) continue;
            const gp_Trsf& tr = loc.Transformation();
            uint32_t base = (uint32_t)(pos.size() / 3);
            for (int n = 1; n <= t->NbNodes(); n++) {
                gp_Pnt p = t->Node(n).Transformed(tr);
                pos.push_back(p.X());
                pos.push_back(p.Y());
                pos.push_back(p.Z());
            }
            bool reversed = f.Orientation() == TopAbs_REVERSED;
            for (int k = 1; k <= t->NbTriangles(); k++) {
                int a, b, c;
                t->Triangle(k).Get(a, b, c);
                if (reversed) std::swap(b, c);
                idx.push_back(base + a - 1);
                idx.push_back(base + b - 1);
                idx.push_back(base + c - 1);
                face.push_back((uint32_t)(i - 1));
            }
        }
        KMesh* m = (KMesh*)std::malloc(sizeof(KMesh));
        m->verts = pos.size() / 3;
        m->tris = face.size();
        m->positions = (double*)std::malloc(sizeof(double) * (pos.size() + 1));
        m->indices = (uint32_t*)std::malloc(sizeof(uint32_t) * (idx.size() + 1));
        m->faces = (uint32_t*)std::malloc(sizeof(uint32_t) * (face.size() + 1));
        std::memcpy(m->positions, pos.data(), sizeof(double) * pos.size());
        std::memcpy(m->indices, idx.data(), sizeof(uint32_t) * idx.size());
        std::memcpy(m->faces, face.data(), sizeof(uint32_t) * face.size());
        return m;
    } catch (...) {
        return nullptr;
    }
}

void kocc_mesh_free(KMesh* m) {
    if (!m) return;
    std::free(m->positions);
    std::free(m->indices);
    std::free(m->faces);
    std::free(m);
}

// What the STEP translator makes ready at its first use, the messages of shape
// healing among it: the repair of a face looks those up as well. To be called
// while nobody else is in the kernel.
void kocc_step_ready(void) {
    try {
        STEPControl_Controller::Init();
        ShapeExtend::Init();
    } catch (...) {
    }
}

// Reads a STEP (AP203/AP214/AP242) file from `path`, scaling lengths to metres.
KShape* kocc_read_step(const char* path) {
    try {
        if (!path) return nullptr;
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("xstep.cascade.unit", "M");
        STEPControl_Reader reader;
        if (!read_text(reader, path)) return nullptr;
        return everything(reader);
    } catch (...) {
        return nullptr;
    }
}

// The same for a STEP file that is not on the disk: `text`, `len` bytes of it.
KShape* kocc_read_step_text(const char* text, size_t len) {
    try {
        if (!text || len == 0) return nullptr;
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("xstep.cascade.unit", "M");
        STEPControl_Reader reader;
        std::istringstream in(std::string(text, len));
        {
            NumberTurn turn;
            if (reader.ReadStream("part", in) != IFSelect_RetDone) return nullptr;
        }
        return everything(reader);
    } catch (...) {
        return nullptr;
    }
}

// Explodes a compound STEP/B-rep shape into its individual solids (or shells if
// no solids are present), writing handles to `out_shapes[0..*out_count]`.
int kocc_explode_solids(const KShape* s, KShape*** out_shapes, size_t* out_count) {
    try {
        if (!s || !out_shapes || !out_count) return 0;
        std::vector<TopoDS_Shape> parts;
        for (TopExp_Explorer ex(s->shape, TopAbs_SOLID); ex.More(); ex.Next()) {
            parts.push_back(ex.Current());
        }
        if (parts.empty()) {
            for (TopExp_Explorer ex(s->shape, TopAbs_SHELL); ex.More(); ex.Next()) {
                parts.push_back(ex.Current());
            }
        }
        if (parts.empty() && !s->shape.IsNull()) {
            parts.push_back(s->shape);
        }
        KShape** arr = (KShape**)std::malloc(sizeof(KShape*) * (parts.size() + 1));
        for (size_t i = 0; i < parts.size(); i++) arr[i] = new KShape{parts[i]};
        *out_shapes = arr;
        *out_count = parts.size();
        return 1;
    } catch (...) {
        return 0;
    }
}

void kocc_shape_array_free(KShape** arr) { std::free(arr); }

// The shapes as one STEP AP214/AP242 file at `path`, its lengths in millimetres
// when `millimetres`, else metres. 1 when written.
int kocc_write_step(const KShape* const* shapes, size_t n, const char* path, int millimetres) {
    try {
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("write.step.schema", "AP214IS");
        Interface_Static::SetCVal("write.step.unit", millimetres ? "MM" : "M");
        // Kreate's shapes are in metres whatever the file says.
        Interface_Static::SetCVal("xstep.cascade.unit", "M");
        STEPControl_Writer w;
        for (size_t i = 0; i < n; i++)
            if (w.Transfer(shapes[i]->shape, STEPControl_AsIs) != IFSelect_RetDone) return 0;
        return w.Write(path) == IFSelect_RetDone ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

int kocc_write_step_named(
    const KShape* const* shapes,
    const char* const* names,
    size_t n,
    const char* path,
    int millimetres,
    int ap242
) {
    try {
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("write.step.schema", ap242 ? "AP242DIS" : "AP214IS");
        Interface_Static::SetCVal("write.step.unit", millimetres ? "MM" : "M");
        Interface_Static::SetCVal("xstep.cascade.unit", "M");
        STEPControl_Writer w;
        for (size_t i = 0; i < n; i++) {
            if (names && names[i] && names[i][0] != '\0') {
                Interface_Static::SetCVal("write.step.product.name", names[i]);
            }
            if (w.Transfer(shapes[i]->shape, STEPControl_AsIs) != IFSelect_RetDone) return 0;
        }
        return w.Write(path) == IFSelect_RetDone ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

// Computes axis-aligned bounding box [xmin, ymin, zmin, xmax, ymax, zmax] in metres,
// from the surfaces themselves: the same before the shape has been cut into triangles
// as after.
int kocc_bbox(const KShape* s, double out_min_max[6]) {
    try {
        if (!s || !out_min_max) return 0;
        Bnd_Box box;
        BRepBndLib::Add(s->shape, box, false);
        if (box.IsVoid()) return 0;
        box.Get(
            out_min_max[0],
            out_min_max[1],
            out_min_max[2],
            out_min_max[3],
            out_min_max[4],
            out_min_max[5]
        );
        return 1;
    } catch (...) {
        return 0;
    }
}

// Packs multiple shapes into a single TopoDS_Compound (used for assembly-wide HLR).
KShape* kocc_compound(const KShape* const* shapes, size_t n) {
    try {
        if (!shapes || n == 0) return nullptr;
        TopoDS_Compound comp;
        BRep_Builder builder;
        builder.MakeCompound(comp);
        for (size_t i = 0; i < n; i++) {
            if (shapes[i] && !shapes[i]->shape.IsNull()) {
                builder.Add(comp, shapes[i]->shape);
            }
        }
        return wrap(comp);
    } catch (...) {
        return nullptr;
    }
}

// Builds a faceted B-rep shell/solid from a triangle mesh so mixed assemblies
// can export mesh-only parts alongside exact analytic B-rep parts in one STEP.
KShape* kocc_solid_from_triangles(
    const double* positions,
    size_t n_verts,
    const uint32_t* tris,
    size_t n_tris
) {
    try {
        if (!positions || !tris || n_verts < 3 || n_tris == 0) return nullptr;
        BRepBuilderAPI_Sewing sew(1e-5);
        size_t added = 0;
        for (size_t i = 0; i < n_tris; i++) {
            uint32_t i0 = tris[i * 3 + 0];
            uint32_t i1 = tris[i * 3 + 1];
            uint32_t i2 = tris[i * 3 + 2];
            if (i0 >= n_verts || i1 >= n_verts || i2 >= n_verts) continue;
            gp_Pnt p0(positions[i0 * 3], positions[i0 * 3 + 1], positions[i0 * 3 + 2]);
            gp_Pnt p1(positions[i1 * 3], positions[i1 * 3 + 1], positions[i1 * 3 + 2]);
            gp_Pnt p2(positions[i2 * 3], positions[i2 * 3 + 1], positions[i2 * 3 + 2]);
            if (p0.Distance(p1) < 1e-9 || p1.Distance(p2) < 1e-9 || p2.Distance(p0) < 1e-9) {
                continue;
            }
            BRepBuilderAPI_MakePolygon poly(p0, p1, p2, true);
            if (!poly.IsDone()) continue;
            BRepBuilderAPI_MakeFace mk(poly.Wire(), true);
            if (!mk.IsDone()) continue;
            sew.Add(mk.Face());
            added++;
        }
        if (added == 0) return nullptr;
        sew.Perform();
        TopoDS_Shape sewn = sew.SewedShape();
        if (sewn.IsNull()) return nullptr;
        if (sewn.ShapeType() == TopAbs_SHELL) {
            BRepBuilderAPI_MakeSolid ms(TopoDS::Shell(sewn));
            if (ms.IsDone()) {
                return wrap(ms.Solid());
            }
        }
        return wrap(sewn);
    } catch (...) {
        return nullptr;
    }
}

// Walks G1-continuous tangent edges starting from the edge nearest `(px, py, pz)`.
// Writes 3*count midpoint doubles into `*out_pts`. Free with `kocc_doubles_free`.
int kocc_tangent_chain(
    const KShape* s,
    double px,
    double py,
    double pz,
    double** out_pts,
    size_t* out_count
) {
    try {
        if (!s || !out_pts || !out_count) return 0;
        Edges beside(s->shape);
        const TopTools_IndexedMapOfShape& edges = beside.all;
        double tol = edge_pick_tolerance(s->shape);
        int seed = beside.at(gp_Pnt(px, py, pz), tol);
        if (seed <= 0) return 0;

        TopTools_IndexedDataMapOfShapeListOfShape vert_edges;
        TopExp::MapShapesAndAncestors(s->shape, TopAbs_VERTEX, TopAbs_EDGE, vert_edges);

        auto edge_tangent_at = [](const TopoDS_Edge& e, const gp_Pnt& vp, gp_Vec& dir) -> bool {
            if (BRep_Tool::Degenerated(e)) return false;
            BRepAdaptor_Curve c(e);
            double u0 = c.FirstParameter();
            double u1 = c.LastParameter();
            gp_Pnt p0 = c.Value(u0);
            gp_Pnt p1 = c.Value(u1);
            double u = (vp.Distance(p0) <= vp.Distance(p1)) ? u0 : u1;
            gp_Pnt p;
            gp_Vec v;
            c.D1(u, p, v);
            if (v.Magnitude() < 1e-12) return false;
            dir = v.Normalized();
            return true;
        };

        std::vector<bool> visited(edges.Extent() + 1, false);
        std::queue<int> q;
        visited[seed] = true;
        q.push(seed);
        std::vector<double> mids;
        while (!q.empty()) {
            int cur_idx = q.front();
            q.pop();
            const TopoDS_Edge& cur = TopoDS::Edge(edges(cur_idx));
            if (BRep_Tool::Degenerated(cur)) continue;
            BRepAdaptor_Curve c(cur);
            gp_Pnt mid = c.Value(0.5 * (c.FirstParameter() + c.LastParameter()));
            mids.push_back(mid.X());
            mids.push_back(mid.Y());
            mids.push_back(mid.Z());

            TopoDS_Vertex v1, v2;
            TopExp::Vertices(cur, v1, v2);
            for (const TopoDS_Vertex& v : {v1, v2}) {
                if (v.IsNull() || !vert_edges.Contains(v)) continue;
                gp_Pnt vp = BRep_Tool::Pnt(v);
                gp_Vec t_cur;
                if (!edge_tangent_at(cur, vp, t_cur)) continue;
                const TopTools_ListOfShape& inc = vert_edges.FindFromKey(v);
                for (TopTools_ListIteratorOfListOfShape it(inc); it.More(); it.Next()) {
                    int nidx = edges.FindIndex(it.Value());
                    if (nidx <= 0 || visited[nidx]) continue;
                    const TopoDS_Edge& nxt = TopoDS::Edge(edges(nidx));
                    gp_Vec t_nxt;
                    if (!edge_tangent_at(nxt, vp, t_nxt)) continue;
                    if (std::abs(t_cur.Dot(t_nxt)) > 0.996) {
                        visited[nidx] = true;
                        q.push(nidx);
                    }
                }
            }
        }
        size_t n = mids.size() / 3;
        double* buf = (double*)std::malloc(sizeof(double) * (mids.size() + 1));
        if (!mids.empty()) std::memcpy(buf, mids.data(), sizeof(double) * mids.size());
        *out_pts = buf;
        *out_count = n;
        return 1;
    } catch (...) {
        return 0;
    }
}

void kocc_doubles_free(double* p) { std::free(p); }

// Gives a text to the caller, who frees it with kocc_bytes_free.
static int hand_over(const std::string& str, char** out_data, size_t* out_len) {
    if (str.empty()) return 0;
    char* buf = (char*)std::malloc(str.size() + 1);
    if (!buf) return 0;
    std::memcpy(buf, str.data(), str.size());
    buf[str.size()] = '\0';
    *out_data = buf;
    *out_len = str.size();
    return 1;
}

// Serializes an exact B-rep shape into OpenCASCADE's lossless BREP text format.
int kocc_to_brep(const KShape* s, char** out_data, size_t* out_len) {
    try {
        if (!s || !out_data || !out_len || s->shape.IsNull()) return 0;
        std::ostringstream oss;
        BRepTools::Write(s->shape, oss);
        return hand_over(oss.str(), out_data, out_len);
    } catch (...) {
        return 0;
    }
}

// Several solids in one shape written as the one part they are, and not as an
// assembly of so many: for as long as this lives.
struct OnePart {
    int before = Interface_Static::IVal("write.step.assembly");
    OnePart() { Interface_Static::SetIVal("write.step.assembly", 0); }
    ~OnePart() { Interface_Static::SetIVal("write.step.assembly", before); }
};

// The shape as the text of a STEP AP214 file, its lengths in millimetres.
int kocc_step_text(const KShape* s, char** out_data, size_t* out_len) {
    try {
        if (!s || !out_data || !out_len || s->shape.IsNull()) return 0;
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("write.step.schema", "AP214IS");
        Interface_Static::SetCVal("write.step.unit", "MM");
        Interface_Static::SetCVal("xstep.cascade.unit", "M");
        OnePart whole;
        STEPControl_Writer w;
        if (w.Transfer(s->shape, STEPControl_AsIs) != IFSelect_RetDone) return 0;
        std::ostringstream oss;
        if (w.WriteStream(oss) != IFSelect_RetDone) return 0;
        return hand_over(oss.str(), out_data, out_len);
    } catch (...) {
        return 0;
    }
}

void kocc_bytes_free(char* p) { std::free(p); }

// Restores an exact B-rep shape from serialized BREP bytes.
KShape* kocc_from_brep(const char* data, size_t len) {
    try {
        if (!data || len == 0) return nullptr;
        std::string str(data, len);
        std::istringstream iss(str);
        TopoDS_Shape shape;
        BRep_Builder builder;
        NumberTurn turn;
        BRepTools::Read(shape, iss, builder);
        if (shape.IsNull()) return nullptr;
        return wrap(shape);
    } catch (...) {
        return nullptr;
    }
}

static char* dup_utf8(const std::string& s) {
    char* buf = (char*)std::malloc(s.size() + 1);
    std::memcpy(buf, s.data(), s.size());
    buf[s.size()] = '\0';
    return buf;
}

static std::string read_label_name(const TDF_Label& lbl) {
    Handle(TDataStd_Name) attr;
    if (lbl.FindAttribute(TDataStd_Name::GetID(), attr)) {
        TCollection_AsciiString ascii(attr->Get());
        return std::string(ascii.ToCString());
    }
    return std::string();
}

static bool read_label_color(
    const Handle(XCAFDoc_ColorTool)& ctool,
    const TDF_Label& lbl,
    const TopoDS_Shape& shape,
    float out_rgb[3]
) {
    Quantity_Color c;
    auto try_label = [&](const TDF_Label& l) -> bool {
        if (ctool->GetColor(l, XCAFDoc_ColorSurf, c) ||
            ctool->GetColor(l, XCAFDoc_ColorGen, c) ||
            ctool->GetColor(l, XCAFDoc_ColorCurv, c)) {
            out_rgb[0] = (float)c.Red();
            out_rgb[1] = (float)c.Green();
            out_rgb[2] = (float)c.Blue();
            return true;
        }
        return false;
    };
    if (try_label(lbl)) return true;
    if (!shape.IsNull()) {
        if (ctool->GetColor(shape, XCAFDoc_ColorSurf, c) ||
            ctool->GetColor(shape, XCAFDoc_ColorGen, c) ||
            ctool->GetColor(shape, XCAFDoc_ColorCurv, c)) {
            out_rgb[0] = (float)c.Red();
            out_rgb[1] = (float)c.Green();
            out_rgb[2] = (float)c.Blue();
            return true;
        }
    }
    return false;
}

// Writes an assembly tree with part names and RGB colors via STEPCAFControl_Writer (XDE).
int kocc_write_step_xde(
    const KXdeWriteNode* nodes,
    size_t n,
    const char* path,
    int millimetres,
    int ap242
) {
    try {
        if (!nodes || n == 0 || !path) return 0;
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("write.step.schema", ap242 ? "AP242DIS" : "AP214IS");
        Interface_Static::SetCVal("write.step.unit", millimetres ? "MM" : "M");
        Interface_Static::SetCVal("xstep.cascade.unit", "M");

        Handle(XCAFApp_Application) app = XCAFApp_Application::GetApplication();
        Handle(TDocStd_Document) doc;
        app->NewDocument("MDTV-XCAF", doc);
        Handle(XCAFDoc_ShapeTool) st = XCAFDoc_DocumentTool::ShapeTool(doc->Main());
        Handle(XCAFDoc_ColorTool) ct = XCAFDoc_DocumentTool::ColorTool(doc->Main());

        std::vector<bool> has_children(n, false);
        for (size_t i = 0; i < n; i++) {
            int32_t p = nodes[i].parent_index;
            if (p >= 0 && (size_t)p < n) has_children[(size_t)p] = true;
        }

        // Create prototype labels: assemblies for group/parent nodes, parts for leaf shapes.
        std::vector<TDF_Label> labels(n);
        for (size_t i = 0; i < n; i++) {
            if (has_children[i] || !nodes[i].shape) {
                labels[i] = st->NewShape();
            } else {
                labels[i] = st->AddShape(nodes[i].shape->shape, Standard_False);
            }
            if (nodes[i].name && nodes[i].name[0] != '\0') {
                TCollection_ExtendedString ext(nodes[i].name, Standard_True);
                TDataStd_Name::Set(labels[i], ext);
            }
            if (nodes[i].has_color) {
                Quantity_Color col(
                    (double)nodes[i].color[0],
                    (double)nodes[i].color[1],
                    (double)nodes[i].color[2],
                    Quantity_TOC_RGB
                );
                ct->SetColor(labels[i], col, XCAFDoc_ColorSurf);
                ct->SetColor(labels[i], col, XCAFDoc_ColorGen);
            }
        }

        // If a parent node ALSO carries its own solid shape, attach it as a leaf child of that assembly.
        for (size_t i = 0; i < n; i++) {
            if (has_children[i] && nodes[i].shape) {
                TDF_Label own_part = st->AddShape(nodes[i].shape->shape, Standard_False);
                if (nodes[i].name && nodes[i].name[0] != '\0') {
                    TCollection_ExtendedString ext(nodes[i].name, Standard_True);
                    TDataStd_Name::Set(own_part, ext);
                }
                if (nodes[i].has_color) {
                    Quantity_Color col(
                        (double)nodes[i].color[0],
                        (double)nodes[i].color[1],
                        (double)nodes[i].color[2],
                        Quantity_TOC_RGB
                    );
                    ct->SetColor(own_part, col, XCAFDoc_ColorSurf);
                    ct->SetColor(own_part, col, XCAFDoc_ColorGen);
                }
                st->AddComponent(labels[i], own_part, TopLoc_Location());
            }
        }

        // Link child labels into their parent assemblies.
        for (size_t i = 0; i < n; i++) {
            int32_t p = nodes[i].parent_index;
            if (p >= 0 && (size_t)p < n && (size_t)p != i) {
                TDF_Label comp = st->AddComponent(labels[(size_t)p], labels[i], TopLoc_Location());
                if (nodes[i].name && nodes[i].name[0] != '\0') {
                    TCollection_ExtendedString ext(nodes[i].name, Standard_True);
                    TDataStd_Name::Set(comp, ext);
                }
            }
        }

        st->UpdateAssemblies();

        STEPCAFControl_Writer writer;
        writer.SetNameMode(Standard_True);
        writer.SetColorMode(Standard_True);
        writer.SetLayerMode(Standard_True);
        bool ok = writer.Transfer(doc, STEPControl_AsIs) && (writer.Write(path) == IFSelect_RetDone);
        app->Close(doc);
        return ok ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

static void walk_xde_label(
    const Handle(XCAFDoc_ShapeTool)& st,
    const Handle(XCAFDoc_ColorTool)& ct,
    const TDF_Label& inst_label,
    const TopLoc_Location& parent_loc,
    int32_t parent_idx,
    std::vector<KXdeReadPart>& out
) {
    TopLoc_Location loc = parent_loc * st->GetLocation(inst_label);
    TDF_Label ref = inst_label;
    if (st->IsReference(inst_label)) {
        st->GetReferredShape(inst_label, ref);
    }

    std::string name = read_label_name(inst_label);
    if (name.empty()) name = read_label_name(ref);

    if (st->IsAssembly(ref)) {
        int32_t my_idx = (int32_t)out.size();
        KXdeReadPart grp{};
        grp.shape = nullptr;
        grp.name = dup_utf8(name);
        grp.parent_index = parent_idx;
        grp.has_color = 0;
        out.push_back(grp);

        TDF_LabelSequence comps;
        st->GetComponents(ref, comps, Standard_False);
        for (Standard_Integer i = 1; i <= comps.Length(); i++) {
            walk_xde_label(st, ct, comps.Value(i), loc, my_idx, out);
        }
        return;
    }

    TopoDS_Shape shape = st->GetShape(ref);
    if (shape.IsNull()) return;
    if (!loc.IsIdentity()) {
        BRepBuilderAPI_Transform tr(shape, loc.Transformation(), Standard_True);
        if (tr.IsDone()) shape = tr.Shape();
    }

    float rgb[3] = {0.0f, 0.0f, 0.0f};
    bool has_col = read_label_color(ct, inst_label, shape, rgb) ||
                   read_label_color(ct, ref, shape, rgb);
    if (!has_col) {
        // Check first sub-face color as a fallback for face-colored STEP files.
        for (TopExp_Explorer ex(shape, TopAbs_FACE); ex.More(); ex.Next()) {
            if (read_label_color(ct, ref, ex.Current(), rgb)) {
                has_col = true;
                break;
            }
        }
    }

    KXdeReadPart part{};
    part.shape = new KShape{shape};
    part.name = dup_utf8(name);
    part.parent_index = parent_idx;
    part.has_color = has_col ? 1 : 0;
    part.color[0] = rgb[0];
    part.color[1] = rgb[1];
    part.color[2] = rgb[2];
    out.push_back(part);
}

// Reads a STEP file via STEPCAFControl_Reader (XDE), preserving assembly
// hierarchy, part names, RGB colors, and exact B-rep solids.
int kocc_read_step_xde(const char* path, KXdeReadPart** out_parts, size_t* out_count) {
    try {
        if (!path || !out_parts || !out_count) return 0;
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("xstep.cascade.unit", "M");

        STEPCAFControl_Reader reader;
        reader.SetNameMode(Standard_True);
        reader.SetColorMode(Standard_True);
        reader.SetLayerMode(Standard_True);
        if (!read_text(reader, path)) return 0;

        Handle(XCAFApp_Application) app = XCAFApp_Application::GetApplication();
        Handle(TDocStd_Document) doc;
        app->NewDocument("MDTV-XCAF", doc);
        if (!reader.Transfer(doc)) {
            app->Close(doc);
            return 0;
        }
        Handle(XCAFDoc_ShapeTool) st = XCAFDoc_DocumentTool::ShapeTool(doc->Main());
        Handle(XCAFDoc_ColorTool) ct = XCAFDoc_DocumentTool::ColorTool(doc->Main());

        TDF_LabelSequence roots;
        st->GetFreeShapes(roots);
        std::vector<KXdeReadPart> parts;
        for (Standard_Integer i = 1; i <= roots.Length(); i++) {
            walk_xde_label(st, ct, roots.Value(i), TopLoc_Location(), -1, parts);
        }
        app->Close(doc);

        if (parts.empty()) return 0;
        KXdeReadPart* arr = (KXdeReadPart*)std::malloc(sizeof(KXdeReadPart) * parts.size());
        std::memcpy(arr, parts.data(), sizeof(KXdeReadPart) * parts.size());
        *out_parts = arr;
        *out_count = parts.size();
        return 1;
    } catch (...) {
        return 0;
    }
}

void kocc_xde_read_free(KXdeReadPart* parts, size_t count) {
    if (!parts) return;
    for (size_t i = 0; i < count; i++) {
        std::free(parts[i].name);
        // Note: `parts[i].shape` ownership is transferred to Rust Shape handles (or NULL).
    }
    std::free(parts);
}

void kocc_free(KShape* s) { delete s; }

}  // extern "C"
