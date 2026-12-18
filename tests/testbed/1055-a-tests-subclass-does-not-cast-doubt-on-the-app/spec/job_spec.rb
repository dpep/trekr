class FakeJob < Job
  def perform
    :faked
  end
end

class Job
  def again
    perform
  end
end
