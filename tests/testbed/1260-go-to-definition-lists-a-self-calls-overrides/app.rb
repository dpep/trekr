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

class Runner
  def run
    step
  end

  def step
  end
end

class RunnerA < Runner
  def step
  end
end

class RunnerB < Runner
  def step
  end
end

class RunnerC < Runner
  def step
  end
end

class RunnerD < Runner
  def step
  end
end

class RunnerE < Runner
  def step
  end
end

class RunnerF < Runner
  def step
  end
end

class RunnerG < Runner
  def step
  end
end

class RunnerH < Runner
  def step
  end
end

class RunnerI < Runner
  def step
  end
end

class RunnerJ < Runner
  def step
  end
end
