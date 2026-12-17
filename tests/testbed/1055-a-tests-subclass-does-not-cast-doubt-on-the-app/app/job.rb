class Job
  def run
    perform
  end

  def perform
    raise NotImplementedError
  end

  def finish
    tidy
  end

  def tidy = nil
end

class RealJob < Job
  def tidy = :tidied
end
