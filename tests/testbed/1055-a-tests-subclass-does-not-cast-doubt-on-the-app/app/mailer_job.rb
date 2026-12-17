module Fast
  def deliver = :fast
end

class MailerJob
  def run
    deliver
  end

  def deliver = :slow
end
