//! Invented graphs: one to show the diagram without a database, another to measure it.

use crate::graph::{Column, DiagramGraph, Mark, Relation, Table};

/// A made-up furniture workshop. `*` marks the primary key, `?` a column that admits NULL, `!` a
/// unique one and `>` the table whose `id` it references.
const WORKSHOP: &str = "
personas.clientes: *id bigint, nombre text, correo text!, telefono text?, alta date
personas.direcciones: *id bigint, cliente_id bigint >clientes, calle text, ciudad text, codigo_postal varchar(10), principal boolean
personas.empleados: *id bigint, nombre text, area_id integer >areas, jefe_id bigint? >empleados, salario numeric(10,2), alta date
personas.areas: *id integer, nombre text!, responsable_id bigint? >empleados
personas.turnos: *id bigint, empleado_id bigint >empleados, entrada timestamptz, salida timestamptz?
ventas.presupuestos: *id bigint, cliente_id bigint >clientes, vendedor_id bigint >empleados, total numeric(12,2), valido_hasta date?
ventas.pedidos: *id bigint, cliente_id bigint >clientes, direccion_id bigint >direcciones, presupuesto_id bigint?! >presupuestos, estado text, creado timestamptz
ventas.lineas_pedido: *pedido_id bigint >pedidos, *numero smallint, mueble_id bigint >muebles, acabado_id integer? >acabados, cantidad integer, precio numeric(12,2)
ventas.facturas: *id bigint, pedido_id bigint >pedidos, numero varchar(20)!, emitida date, total numeric(12,2)
ventas.pagos: *id bigint, factura_id bigint >facturas, metodo text, importe numeric(12,2), recibido timestamptz
ventas.entregas: *id bigint, pedido_id bigint >pedidos, conductor_id bigint? >empleados, prevista date, realizada timestamptz?
catalogo.categorias: *id integer, nombre text, superior_id integer? >categorias
catalogo.muebles: *id bigint, categoria_id integer >categorias, nombre text, descripcion text?, precio_base numeric(12,2), activo boolean
catalogo.acabados: *id integer, nombre text!, recargo numeric(6,2)
catalogo.fotos: *id bigint, mueble_id bigint >muebles, ruta text, orden smallint
taller.piezas: *id bigint, mueble_id bigint >muebles, madera_id integer >maderas, largo_mm integer, ancho_mm integer, grosor_mm integer
taller.uniones: *pieza_a_id bigint >piezas, *pieza_b_id bigint >piezas, tipo text, holgura_mm numeric(4,2)?
taller.ordenes: *id bigint, pedido_id bigint >pedidos, encargado_id bigint >empleados, estado text, inicio date?, fin date?
taller.tareas: *id bigint, orden_id bigint >ordenes, pieza_id bigint? >piezas, maquina_id integer? >maquinas, empleado_id bigint >empleados, minutos integer
taller.maquinas: *id integer, nombre text, modelo text?, comprada date?
taller.mantenimientos: *id bigint, maquina_id integer >maquinas, fecha date, detalle text?, costo numeric(10,2)
almacen.proveedores: *id integer, nombre text, pais char(2), correo text?
almacen.maderas: *id integer, especie text, densidad_kg_m3 numeric(6,1), certificada boolean
almacen.lotes: *id bigint, madera_id integer >maderas, proveedor_id integer >proveedores, volumen_m3 numeric(8,3), recibido date
almacen.consumos: *id bigint, lote_id bigint >lotes, orden_id bigint >ordenes, volumen_m3 numeric(8,3)
sistema.ajustes: *clave text, valor jsonb, actualizado timestamptz
sistema.auditoria: *id bigint, tabla text, accion text, datos jsonb?, momento timestamptz
";

pub fn workshop() -> DiagramGraph {
    let mut graph = DiagramGraph::default();
    let mut references = Vec::new();
    for line in WORKSHOP.lines().filter(|l| !l.is_empty()) {
        let (name, columns) = line.split_once(": ").expect("«table: columns»");
        let (schema, name) = name.split_once('.').expect("«schema.table»");
        let mut table = Table {
            mark: Mark::Same,
            schema: schema.into(),
            name: name.into(),
            columns: Vec::new(),
        };
        // A plain comma also separates the digits of `numeric(10,2)`.
        for text in columns.split(", ") {
            let (text, target) = match text.split_once(" >") {
                Some((text, target)) => (text, Some(target)),
                None => (text, None),
            };
            let (name, data_type) = text.split_once(' ').expect("«column type»");
            if let Some(target) = target {
                references.push((graph.tables.len(), table.columns.len(), target));
            }
            table.columns.push(Column {
                mark: Mark::Same,
                name: name.trim_start_matches('*').into(),
                data_type: data_type.trim_end_matches(['?', '!']).into(),
                primary_key: name.starts_with('*'),
                foreign_key: target.is_some(),
                nullable: data_type.contains('?'),
                unique: data_type.contains('!'),
            });
        }
        graph.tables.push(table);
    }
    for (source, column, target) in references {
        let tables = &graph.tables;
        let position = tables.iter().position(|t| t.name == target);
        graph.relations.push(Relation {
            mark: Mark::Same,
            name: format!(
                "{}_{}_fkey",
                tables[source].name, tables[source].columns[column].name
            ),
            source,
            source_columns: vec![column],
            target: position.expect("the referenced table is in the list"),
            target_columns: vec![0],
        });
    }
    graph
}

/// A graph of any size, always the same for the same arguments. Some tables get many relations
/// and others none, with cycles and self-references, as in a real schema.
pub fn synthetic(tables: usize, relations: usize) -> DiagramGraph {
    let mut random = Lcg(0x5EED);
    let mut graph = DiagramGraph::default();
    for i in 0..tables {
        let columns = (0..3 + random.below(12)).map(|c| Column {
            name: if c == 0 {
                "id".into()
            } else {
                format!("columna_{c}")
            },
            data_type: ["bigint", "text", "numeric(12,2)", "timestamptz"][random.below(4)].into(),
            primary_key: c == 0,
            nullable: c > 0 && random.below(3) == 0,
            ..Column::default()
        });
        graph.tables.push(Table {
            mark: Mark::Same,
            schema: format!("esquema_{}", i % 7),
            name: format!("tabla_{i:03}"),
            columns: columns.collect(),
        });
    }
    if tables == 0 {
        return graph;
    }
    for i in 0..relations {
        let source = random.below(tables);
        // Mostly towards earlier tables, as when a schema grows, and the first ones more often.
        // One in twenty goes anywhere, which is what closes cycles.
        let limit = if random.below(20) == 0 {
            tables
        } else {
            source + 1
        };
        let target = random.below(limit) * random.below(limit) / limit;
        let column = 1 + random.below(graph.tables[source].columns.len() - 1);
        graph.tables[source].columns[column].foreign_key = true;
        graph.relations.push(Relation {
            mark: Mark::Same,
            name: format!("fk_{i}"),
            source,
            source_columns: vec![column],
            target,
            target_columns: vec![0],
        });
    }
    graph
}

/// Tiny pseudorandom generator: the sample does not need a dependency.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % limit
    }
}
