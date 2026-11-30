import sys, json, collections, datetime as dt
from mcap.reader import make_reader
from google.protobuf import descriptor_pb2, descriptor_pool, message_factory
import av

path = sys.argv[1]
f = open(path, "rb"); r = make_reader(f)
s = r.get_summary()
print("channels:")
for cid, ch in sorted(s.channels.items()):
    sc = s.schemas[ch.schema_id]
    print(f"  {ch.topic:24s} {ch.message_encoding:9s} {sc.name or '-':28s} {sc.encoding:12s} n={s.statistics.channel_message_counts.get(cid)}")
st = s.statistics
print("time range:", dt.datetime.fromtimestamp(st.message_start_time/1e9, dt.timezone.utc), "->",
      dt.datetime.fromtimestamp(st.message_end_time/1e9, dt.timezone.utc))
print("attachments:", [(a.name, a.media_type, a.data_size) for a in s.attachment_indexes])
for m in r.iter_metadata():
    print("metadata", m.name, dict(list(m.metadata.items())[:12]))

# decode protobuf types dynamically
pool = descriptor_pool.DescriptorPool(); classes = {}
def cls_for(schema):
    if schema.name not in classes:
        fds = descriptor_pb2.FileDescriptorSet.FromString(schema.data)
        for fd in fds.file:
            try: pool.Add(fd)
            except Exception: pass
        classes[schema.name] = message_factory.GetMessageClass(pool.FindMessageTypeByName(schema.name))
    return classes[schema.name]

dec = av.CodecContext.create("h264", "r")
frames = 0; kf_with_sps = 0; kfs = 0; ptypes = collections.Counter(); first = {}
vid_ts = []
for schema, ch, msg in r.iter_messages():
    if ch.topic not in first:
        first[ch.topic] = msg.log_time
    if ch.topic.startswith("/ardupilot/") and ch.topic not in ("/ardupilot/x",):
        if ch.topic == "/ardupilot/GPS" and "gps_sample" not in first:
            first["gps_sample"] = json.loads(msg.data)
        continue
    if schema.encoding == "protobuf":
        o = cls_for(schema).FromString(msg.data)
        if ch.topic == "/gps" and "fix" not in first: first["fix"] = (o.latitude, o.longitude, o.altitude)
        if ch.topic == "/tf" and "tf" not in first: first["tf"] = str(o.rotation).replace("\n"," ")
        if ch.topic.startswith("/video/"):
            data = o.data
            assert data[:4] == b"\x00\x00\x00\x01" or data[:3] == b"\x00\x00\x01", "not Annex B"
            nal_types = set()
            i = 0
            while True:
                j = data.find(b"\x00\x00\x01", i)
                if j < 0: break
                nal_types.add(data[j+3] & 0x1f); i = j + 3
            if 5 in nal_types:
                kfs += 1; kf_with_sps += 7 in nal_types
            vid_ts.append(o.timestamp.seconds + o.timestamp.nanos/1e9)
            for fr in dec.decode(av.Packet(data)):
                frames += 1; ptypes[str(fr.pict_type)] += 1
print("sample GPS json:", first.get("gps_sample"))
print("first fix:", first.get("fix")); print("first tf rotation:", first.get("tf"))
print(f"video: {frames} frames decoded, keyframes={kfs}, keyframes with SPS={kf_with_sps}, picture types={dict(ptypes)}")
t0 = first["/ardupilot/ATT"]/1e9
print(f"video span relative to log start: {vid_ts[0]-t0:.2f}s -> {vid_ts[-1]-t0:.2f}s")
