import os

# Getting the current work directory (cwd)
thisdir = os.getcwd()

# r=root, d=directories, f = files

series = []

for r, d, f in os.walk("E:/MEDIA/TV/"):
    # folder = r.replace("\\", "/").split("/")
    # if folder not in series:
    #     series.append(folder)
    for file in f:
        if file.split(".")[-1] in ["mkv", "mp4"]:
            folders = r.replace("\\", "/").split("/")
            for folder in folders:
                # if "[seiton] " in folder:
                # if folder == "Kusuriya no Hitorigoto":
                if 1:
                    seriesname = folder.replace("[seiton] ", "")
                    seriesnames = seriesname.replace("-", "||").replace("]", "||").replace("[", "||").replace("(", "||").replace(")", "||").replace(".", " ").split("||")
                    name = ""
                    for possible in seriesnames:
                        if len(possible) > len(name):
                            name = possible
                    seriesname = name
                    if seriesname not in series:
                        series.append(seriesname)
                        for ep in f:
                            if ep.split(".")[-1] in ["mkv", "mp4"]:
                                ep = ep.replace("E", " ").replace("e", " ").replace(".", " ").replace("_", " ").replace("v", " ").replace("-", " ").split(" ")
                                num = -1
                                for thing in ep:
                                    try:
                                        num = int(thing)
                                    except Exception:
                                        pass
                                if num == -1:
                                    print("-----------------------")
                                    print(ep)
                                    print(f)
                                    print(num)
                                else:
                                    print(f"{name} - ep {num}")
            # print(os.path.join(r, file))

print(series)
