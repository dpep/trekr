class Adapter
  def connect
    configure
  end

  def configure
  end
end

class SqliteAdapter < Adapter
  def configure
  end
end

class PgAdapter < Adapter
  def configure
  end
end

class Plain
  def run
    helper
  end

  def helper
  end
end
